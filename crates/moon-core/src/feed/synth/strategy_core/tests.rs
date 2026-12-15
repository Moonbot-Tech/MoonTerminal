use moonproto::{FieldValue, StrategyFieldType};

use super::*;

/// A core with one kind: a defaulted int, a checkbox, a text field.
fn core() -> StrategyCore {
    let mut core = StrategyCore::new(vec![CoreKind {
        ordinal: 5,
        name: "PumpsDetection",
        sections: vec![CoreSection {
            title: "Triggers  Master / Slave",
            fields: vec![
                CoreField {
                    name: "TriggerSeconds",
                    ty: StrategyFieldType::Int32,
                    ui: SchemaFieldUi::Edit,
                    picklist: &[],
                    default: Some(FieldValue::Int32(60)),
                },
                CoreField {
                    name: "ActiveTrigger",
                    ty: StrategyFieldType::Bool,
                    ui: SchemaFieldUi::Checkbox,
                    picklist: &[],
                    default: None,
                },
                CoreField {
                    name: "TriggerByKey",
                    ty: StrategyFieldType::String,
                    ui: SchemaFieldUi::Edit,
                    picklist: &[],
                    default: None,
                },
            ],
        }],
    }]);
    core.add(
        7,
        5,
        "Folder",
        true,
        &[
            ("TriggerSeconds", "60"),
            ("ActiveTrigger", "NO"),
            ("TriggerByKey", "10=30"),
        ],
    );
    core
}

fn fields(core: &StrategyCore) -> Vec<(String, String)> {
    core.rows().remove(0).fields
}

/// A value equal to its default is not stored, as a core omits it from the wire; the rest is
/// formatted exactly as the live feed formats it.
///
/// Mutation: store every value — the row then carries `TriggerSeconds=60` and `ActiveTrigger=No`,
/// which a live core never sends, and a reader that treats presence as "set" misreads both.
#[test]
fn a_value_equal_to_its_default_is_not_stored() {
    assert_eq!(
        fields(&core()),
        vec![("TriggerByKey".to_string(), "10=30".to_string())]
    );
}

/// The schema goes out with the default a core declares and none where it declares none.
#[test]
fn the_schema_carries_declared_defaults_only() {
    let schema = core().schema();
    let section = &schema.kinds[0].sections[0];
    assert_eq!(section.title, "Triggers  Master / Slave");
    let defaults: Vec<Option<&str>> = section
        .fields
        .iter()
        .map(|field| field.default.as_deref())
        .collect();
    assert_eq!(defaults, vec![Some("60"), None, None]);
    assert_eq!(section.fields[0].type_name, "Int32");
}

/// An edit is stored, the list goes out again with it, and the edit resolves `Confirmed`.
///
/// Mutation: drop the `Strategies` send — the pending marker clears onto the old value; or resolve
/// nothing — every Apply sits Pending until its window runs out, which is what this replaces.
#[test]
fn an_edit_is_stored_reported_and_confirmed() {
    let mut core = core();
    let (data, rx) = std::sync::mpsc::channel();
    let tx = FeedTx::new(data, None);
    let cmd = CoreCmd::EditStrategyFields {
        edits: vec![(
            7,
            vec![
                ("ActiveTrigger".to_string(), "Yes".to_string()),
                ("TriggerSeconds".to_string(), "45".to_string()),
            ],
        )],
        apply_to_orders: false,
    };
    core.answer(&cmd, 1_700_000_000_000, &tx);
    let Ok(FeedMsg::Strategies(rows)) = rx.try_recv() else {
        panic!("the edited list goes out first");
    };
    let row = &rows[0];
    assert!(row.fields.contains(&("ActiveTrigger".into(), "Yes".into())));
    assert!(row.fields.contains(&("TriggerSeconds".into(), "45".into())));
    assert_eq!(row.last_edit_ms, 1_700_000_000_000);
    let Ok(FeedMsg::StrategyEdits(edits)) = rx.try_recv() else {
        panic!("then the verdict");
    };
    assert!(edits.open.is_empty());
    assert_eq!(edits.resolved.len(), 1);
    assert_eq!(edits.resolved[0].id, 7);
    assert_eq!(edits.resolved[0].result, StrategyEditResult::Confirmed);
    // The version comes back as it was, as the live sender sends it untouched.
    assert_eq!(edits.resolved[0].sent_revision, (1, 1_700_000_000_000));
    assert_eq!(
        edits.resolved[0].actual.fields.get("TriggerSeconds"),
        Some(&FieldValue::Int32(45))
    );
    assert!(rx.try_recv().is_err(), "nothing else is sent");
}

/// Setting a field back to its default removes it, as the core then stops sending it.
#[test]
fn an_edit_back_to_the_default_removes_the_field() {
    let mut core = core();
    let resolved = core.apply(&[(7, vec![("TriggerByKey".into(), String::new())])], 1);
    assert_eq!(resolved.len(), 1);
    assert!(fields(&core).is_empty());
}

/// What the live sender would refuse changes nothing and resolves nothing: a field the kind does
/// not show, text that is no value of the type, a strategy the core lacks.
#[test]
fn an_edit_the_sender_refuses_resolves_nothing() {
    let mut core = core();
    let before = fields(&core);
    let resolved = core.apply(
        &[
            (7, vec![("TriggerKey".into(), "10".into())]),
            (7, vec![("TriggerSeconds".into(), "4.5".into())]),
            (99, vec![("TriggerByKey".into(), "1".into())]),
        ],
        1,
    );
    assert!(resolved.is_empty());
    assert_eq!(fields(&core), before);
    assert_eq!(core.rows()[0].last_edit_ms, 0);
}

/// A value equal to the one held is still an edit the live sender sends, so it is confirmed too.
///
/// Mutation: resolve only a change — a watcher that wrote the value already there (the tuner's
/// save, a coin-menu blacklist) waits on a verdict that never comes.
#[test]
fn an_edit_to_the_held_value_is_confirmed() {
    let mut core = core();
    let resolved = core.apply(&[(7, vec![("TriggerByKey".into(), "10=30".into())])], 5);
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].sent_revision, (1, 5));
    assert_eq!(
        fields(&core),
        vec![("TriggerByKey".to_string(), "10=30".to_string())]
    );
}

/// The whole list comes back on request, with the result that ends the window's wait.
///
/// Mutation: drop the result, and the bench's refresh stays "running" for the whole session.
#[test]
fn a_list_request_is_answered_with_the_list() {
    let mut core = core();
    let (data, rx) = std::sync::mpsc::channel();
    let tx = FeedTx::new(data, None);
    core.answer(&CoreCmd::RefreshStrategies, 1, &tx);
    let Ok(FeedMsg::EngineActions(results)) = rx.try_recv() else {
        panic!("the result must come");
    };
    assert!(results[0].success);
    assert_eq!(results[0].kind, EngineActionKind::RequestStrategiesSnapshot);
    let Ok(FeedMsg::Strategies(rows)) = rx.try_recv() else {
        panic!("and the list with it");
    };
    assert_eq!(rows.len(), 1);
}

/// Commands other than a field edit and a list request are left unanswered.
#[test]
fn other_commands_send_nothing() {
    let mut core = core();
    let (data, rx) = std::sync::mpsc::channel();
    let tx = FeedTx::new(data, None);
    core.answer(&CoreCmd::DeleteStrategy { id: 7 }, 1, &tx);
    assert!(rx.try_recv().is_err());
    assert_eq!(core.rows().len(), 1);
}
