use moon_core::feed::{
    SchemaField, SchemaFieldUi, SchemaKind, SchemaSection, StrategyEditPhase, StrategyEditRow,
    StrategyRow, StrategySchemaModel,
};
use moon_core::session::CoreStore;
use moon_core::telegram::web::dto::{StrategyEditErrorDto, StrategyFieldControlDto};

use super::{build_params, check_edit};

fn field(name: &str, type_name: &str, ui: SchemaFieldUi, picklist: &[&str]) -> SchemaField {
    SchemaField {
        name: name.into(),
        type_name: type_name.into(),
        ui,
        picklist: picklist.iter().map(|s| s.to_string()).collect(),
        default: Some(format!("D_{name}")),
    }
}

fn row(id: u64, kind: u8, last_edit_ms: i64, fields: &[(&str, &str)]) -> StrategyRow {
    StrategyRow {
        id,
        name: format!("UNIT_{id:02}"),
        kind: format!("KIND_{kind}"),
        kind_ordinal: kind,
        // A path MoonProto rejects (a doubled separator): one folder named by its raw text, as the
        // Strategies tree shows it. The editor used to read it as `A/B`, the separator fallback
        // that guessed nested folders; that fallback is gone.
        folder_path: "A//B".into(),
        checked: true,
        last_edit_ms,
        active: None,
        is_short: false,
        fields: fields
            .iter()
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect(),
    }
}

/// Kind 1 has `Price` (double), `Mode` (combo with a list), `Note` (combo without a list) and
/// `Flag` (checkbox) in two sections; kind 2 shares only `Price` and `Flag`.
fn store() -> CoreStore {
    let mut store = CoreStore::default();
    store.ensure(1);
    let data = store.core_mut(1).unwrap();
    data.schema = Some(StrategySchemaModel {
        kinds: vec![
            SchemaKind {
                ordinal: 1,
                name: "KIND_1".into(),
                sections: vec![
                    SchemaSection {
                        title: "MAIN".into(),
                        fields: vec![
                            field("Price", "Double", SchemaFieldUi::Edit, &[]),
                            field("Mode", "String", SchemaFieldUi::Combo, &["X", "Y"]),
                            field("Note", "String", SchemaFieldUi::Combo, &[]),
                        ],
                    },
                    SchemaSection {
                        title: "EXTRA".into(),
                        fields: vec![field("Flag", "Bool", SchemaFieldUi::Checkbox, &[])],
                    },
                ],
            },
            SchemaKind {
                ordinal: 2,
                name: "KIND_2".into(),
                sections: vec![SchemaSection {
                    title: "ONLY".into(),
                    fields: vec![
                        field("Flag", "Bool", SchemaFieldUi::Checkbox, &[]),
                        field("Price", "Double", SchemaFieldUi::Edit, &[]),
                    ],
                }],
            },
        ],
    });
    data.strategies = vec![
        row(10, 1, 100, &[("Price", "1.5"), ("Mode", "Y")]),
        row(11, 1, 200, &[("Price", "2")]),
        row(12, 2, 300, &[("Price", "1.5"), ("Flag", "Yes")]),
    ];
    store
}

/// One strategy: the schema's sections in order, stored values, defaults marked, and each
/// field's control as the terminal draws it. Mutation: take the control from the type name, or
/// read the value from the default when the row stores it — `Mode` and `Price` would change.
#[test]
fn single_strategy_lays_out_its_kind_sections() {
    let store = store();
    let dto = build_params(store.core(1).unwrap(), 1, "CORE_A", &[10], true).unwrap();
    assert!(dto.schema && dto.can_edit);
    // The core's own spelling, neither guessed into `A/B` nor re-quoted as `"A//B"`.
    assert_eq!(dto.targets[0].path, "A//B");
    assert_eq!(dto.targets[0].revision, 100);
    let titles: Vec<_> = dto.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["MAIN", "EXTRA"]);
    let main = &dto.sections[0].fields;
    assert_eq!(
        (main[0].value.as_deref(), main[0].default),
        (Some("1.5"), false)
    );
    assert_eq!(main[1].control, StrategyFieldControlDto::Pick);
    assert_eq!(main[1].choices, ["X", "Y"]);
    assert_eq!(main[1].value.as_deref(), Some("Y"));
    // A combo the core sent no list for is free text, and an unstored field shows the default.
    assert_eq!(main[2].control, StrategyFieldControlDto::Text);
    assert!(main[2].choices.is_empty());
    assert_eq!(
        (main[2].value.as_deref(), main[2].default),
        (Some("D_Note"), true)
    );
    assert_eq!(
        dto.sections[1].fields[0].control,
        StrategyFieldControlDto::Check
    );
}

/// A selection shows only the settings every kind has, in the first strategy's order, and a
/// setting whose values differ carries none. Mutation: skip the intersection (Mode would leak
/// into a group with a kind-2 strategy) or compare only the first two rows.
#[test]
fn group_keeps_shared_settings_and_marks_mixed_values() {
    let store = store();
    let dto = build_params(store.core(1).unwrap(), 1, "CORE_A", &[10, 12], false).unwrap();
    assert!(!dto.can_edit);
    let names: Vec<_> = dto
        .sections
        .iter()
        .flat_map(|s| s.fields.iter().map(|f| f.name.as_str()))
        .collect();
    assert_eq!(names, ["Price", "Flag"]);
    // Price 1.5 on both; Flag is the default on 10 and Yes on 12.
    assert_eq!(dto.sections[0].fields[0].value.as_deref(), Some("1.5"));
    let flag = &dto.sections[1].fields[0];
    assert_eq!((flag.value.as_deref(), flag.default), (None, false));
    let three = build_params(store.core(1).unwrap(), 1, "CORE_A", &[10, 12, 11], true).unwrap();
    assert_eq!(three.sections[0].fields[0].value, None);
    assert_eq!(three.sections[0].fields[0].values, ["1.5", "1.5", "2"]);
    assert_eq!(
        three.sections[1].fields[0].values,
        ["D_Flag", "Yes", "D_Flag"]
    );
}

/// Even two rows of the same kind cannot share the name control or clear both names.
#[test]
fn strategy_name_is_single_only() {
    let mut store = store();
    let data = store.core_mut(1).unwrap();
    data.schema.as_mut().unwrap().kinds[0].sections[0]
        .fields
        .push(field("StrategyName", "String", SchemaFieldUi::Edit, &[]));
    let has_name = |ids: &[u64]| {
        build_params(data, 1, "CORE_A", ids, true)
            .unwrap()
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .any(|field| field.name == "StrategyName")
    };
    assert!(has_name(&[10]));
    assert!(!has_name(&[10, 11]));
    let clear = [("StrategyName".into(), String::new())];
    assert!(check_edit(data, &[(10, 100)], &clear).is_ok());
    let error = check_edit(data, &[(10, 100), (11, 200)], &clear).unwrap_err();
    assert_eq!(error.invalid, ["StrategyName"]);
    let alias = [("strategyname".into(), String::new())];
    assert!(check_edit(data, &[(10, 100)], &alias).is_err());
    assert!(check_edit(data, &[(10, 100), (11, 200)], &alias).is_err());
}

/// A sent edit the core has not resolved shows the sent values and marks the strategy pending,
/// so a re-read right after a save does not show the old value as if the save were lost.
#[test]
fn open_edit_shows_the_sent_values() {
    let mut store = store();
    store.core_mut(1).unwrap().strategy_edits = vec![StrategyEditRow {
        id: 10,
        phase: StrategyEditPhase::Pending,
        submitted_at_ms: 0,
        fields: vec![("Price".into(), "9".into())],
    }];
    let dto = build_params(store.core(1).unwrap(), 1, "CORE_A", &[10], true).unwrap();
    assert!(dto.targets[0].pending);
    assert_eq!(dto.sections[0].fields[0].value.as_deref(), Some("9"));
    // Timed out: the core never confirmed it, so the stored value stands and nothing waits.
    store.core_mut(1).unwrap().strategy_edits[0].phase = StrategyEditPhase::TimedOut;
    let dto = build_params(store.core(1).unwrap(), 1, "CORE_A", &[10], true).unwrap();
    assert!(!dto.targets[0].pending);
    assert_eq!(dto.sections[0].fields[0].value.as_deref(), Some("1.5"));
}

/// An unknown id reads nothing; a core without a schema answers without sections.
#[test]
fn unknown_strategy_or_missing_schema() {
    let mut store = store();
    assert!(build_params(store.core(1).unwrap(), 1, "CORE_A", &[10, 99], true).is_none());
    store.core_mut(1).unwrap().schema = None;
    let dto = build_params(store.core(1).unwrap(), 1, "CORE_A", &[10], true).unwrap();
    assert!(!dto.schema);
    assert!(dto.sections.is_empty());
}

/// The save refuses a moved revision (naming only that strategy), a setting a target's kind
/// lacks, and free text its type cannot hold; otherwise every target gets every field.
#[test]
fn edit_checks_revision_kind_and_value() {
    let store = store();
    let data = store.core(1).unwrap();
    let fields = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, t)| (n.to_string(), t.to_string()))
            .collect()
    };
    let stale = check_edit(data, &[(10, 100), (11, 199)], &fields(&[("Price", "3")])).unwrap_err();
    assert_eq!(stale.error, Some(StrategyEditErrorDto::Stale));
    assert_eq!(stale.stale, ["11"]);
    let lacking = check_edit(data, &[(10, 100), (12, 300)], &fields(&[("Mode", "X")])).unwrap_err();
    assert_eq!(lacking.error, Some(StrategyEditErrorDto::Invalid));
    assert_eq!(lacking.invalid, ["Mode"]);
    let typo = check_edit(data, &[(10, 100)], &fields(&[("Price", "1.5x")])).unwrap_err();
    assert_eq!(typo.invalid, ["Price"]);
    let gone = check_edit(data, &[(99, 0)], &fields(&[("Price", "1")])).unwrap_err();
    assert_eq!(gone.error, Some(StrategyEditErrorDto::NotFound));
    let sent = check_edit(
        data,
        &[(10, 100), (12, 300)],
        &fields(&[("Price", "0,5"), ("Flag", "No")]),
    )
    .unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].0, 12);
    assert_eq!(sent[1].1, fields(&[("Price", "0,5"), ("Flag", "No")]));
}
