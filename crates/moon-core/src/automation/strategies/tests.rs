//! Machine-facing values must not inherit the UI's six-decimal formatting loss.

use super::*;
use moon_strategy_ops::recording::golden::edit_time;

/// UI precision and JavaScript number limits must not change model-visible strategy values.
#[test]
fn exact_values_survive_unrelated_strategy_fields_and_javascript_integer_limits() {
    assert_eq!(
        value(&FieldValue::Double(0.000000123456789)),
        json!(0.000000123456789)
    );
    assert_eq!(
        value(&FieldValue::UInt64(18_446_744_073_709_551_615)),
        json!("18446744073709551615")
    );
    assert_eq!(
        value(&FieldValue::Int64(-9_223_372_036_854_775_808)),
        json!("-9223372036854775808")
    );
}

/// A schema with no kinds and no fields: the name guard runs before anything reads the schema.
fn empty_schema() -> StrategySchema {
    StrategySchema {
        format_version: 0,
        kinds: Vec::new(),
        fields: Vec::new(),
    }
}

/// One retained strategy of `kind` carrying `name` as its `StrategyName`.
fn named(id: u64, kind: StrategyKind, name: &str) -> StrategySnapshot {
    let mut fields = moonproto::StrategyFields::new();
    fields.insert("StrategyName", FieldValue::String(name.to_string()));
    StrategySnapshot::new(id, 1, 0, false, kind, "", fields)
}

/// Using the desired row after timeout would reject a valid preview or hide a later core change.
#[test]
fn delete_rechecks_the_confirmed_row_after_timeout() {
    use moon_strategy_ops::view::{OpenEdit, StrategyState};
    use moonproto::{MoonTime, StrategyEditStatus};

    let mut state = StrategyState {
        confirmed: vec![named(7, StrategyKind::MANUAL, "UNIT_01")],
        active_strategy_ids: Some(vec![].into()),
        ..Default::default()
    };
    let schema = empty_schema();
    let action = Action::StrategyDelete { id: 7 };
    let preview = transform(&mut state.confirmed.clone(), &schema, &action, None, true).unwrap();
    let recheck = |state: &StrategyState| -> Result<()> {
        let target = delete_row(StrategyView::from_state(state), 7)?;
        apply(
            &mut vec![target.clone()],
            Some(&schema),
            &action,
            &preview,
            &edit_time(100),
            true,
        )?;
        Ok(())
    };
    let edit = |status| OpenEdit {
        status,
        submitted_at: MoonTime::from_unix_millis(10),
        desired: named(7, StrategyKind::MANUAL, "UNIT_02"),
    };
    state
        .open_edits
        .insert(7, edit(StrategyEditStatus::Pending));
    assert_eq!(
        recheck(&state).unwrap_err().to_string(),
        "a strategy edit is awaiting core confirmation"
    );
    state
        .open_edits
        .insert(7, edit(StrategyEditStatus::TimedOut));
    recheck(&state).unwrap();
    state.confirmed[0].last_date += 1;
    assert!(
        recheck(&state)
            .unwrap_err()
            .to_string()
            .contains("changed since preview")
    );
}

/// The core set from the field report: a Manual strategy already named `Fast - 1`.
fn core_with_manual() -> Vec<StrategySnapshot> {
    vec![named(1, StrategyKind::MANUAL, "Fast - 1")]
}

/// The error text a refusal carries, or a panic naming what came back instead.
fn refusal(result: Result<Value>) -> String {
    match result {
        Ok(preview) => panic!("expected a refusal, got preview {preview}"),
        Err(error) => format!("{error:#}"),
    }
}

/// A MoonHook created under a name a Manual already carries is refused: `UseHookStrategy` names
/// its hook by name, and the core then resolved the Manual's parameters instead of the hook's.
#[test]
fn create_refuses_a_name_another_strategy_on_the_core_carries() {
    let mut full = core_with_manual();
    let action = Action::StrategyCreate {
        strategy_kind: StrategyKind::MOON_HOOK.ordinal(),
        name: "Fast - 1".to_string(),
        path: String::new(),
        fields: Default::default(),
    };
    let error = refusal(transform(&mut full, &empty_schema(), &action, None, true));
    assert!(error.contains("already used"), "{error}");
    assert_eq!(full.len(), 1, "a refused create must not land in the set");
}

/// One strategy's part of an edit, setting `fields`.
fn part(id: u64, fields: &[(&str, Value)]) -> StrategyFieldEdit {
    StrategyFieldEdit {
        id,
        fields: fields
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect(),
        checked: None,
        path: None,
    }
}

/// An edit of `parts`, not applied to orders.
fn edit(parts: Vec<StrategyFieldEdit>) -> Action {
    Action::StrategyEdit {
        edits: parts,
        apply_to_orders: false,
    }
}

#[cfg(feature = "moonproto-diagnostics")]
fn drops_schema() -> StrategySchema {
    let kind = "DropsDetection";
    let mut bytes = vec![1, 1, StrategyKind::DROPS.ordinal(), kind.len() as u8];
    bytes.extend_from_slice(kind.as_bytes());
    let fields = [
        ("StrategyName", 5, None),
        ("SignalType", 5, Some(kind)),
        ("EmulatorMode", 1, None),
        ("LastEditDate", 5, None),
        ("TriggerKey", 2, None),
    ];
    bytes.extend_from_slice(&(fields.len() as u16).to_le_bytes());
    for (name, wire_type, choice) in fields {
        bytes.push(name.len() as u8);
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&[wire_type, if choice.is_some() { 0x12 } else { 0 }, 1]);
        if let Some(choice) = choice {
            bytes.extend_from_slice(&(choice.len() as u16).to_le_bytes());
            bytes.extend_from_slice(choice.as_bytes());
        }
    }
    StrategySchema::parse_plain(&bytes).expect("valid SDK fixture schema")
}

/// A full-width live ID cannot exhaust creation, and apply must reuse the previewed free ID.
#[test]
fn create_uses_the_previewed_id_and_refuses_a_later_collision() {
    let kind = StrategyKind::DROPS;
    let mut full = vec![named(u64::MAX, kind, "UNIT_01")];
    let id = create_id(&full, None).unwrap();
    assert!(![0, u64::MAX].contains(&id));

    let preview = json!({"id": id.to_string()});
    assert_eq!(create_id(&full, Some(&preview)).unwrap(), id);
    full.push(named(id, kind, "UNIT_02"));
    let error = create_id(&full, Some(&preview)).unwrap_err();
    assert!(error.to_string().contains("ID is unavailable"));
}

#[cfg(feature = "moonproto-diagnostics")]
#[test]
fn trigger_key_create_preview_checks_domain_and_sdk_int32_type() {
    let schema = drops_schema();
    let create = |key| Action::StrategyCreate {
        strategy_kind: StrategyKind::DROPS.ordinal(),
        name: "Trigger key fixture".into(),
        path: String::new(),
        fields: [
            ("EmulatorMode".into(), json!(true)),
            ("TriggerKey".into(), key),
        ]
        .into(),
    };

    for (input, key) in [
        (json!(0), 0),
        (json!(1), 1),
        (json!(200), 200),
        (json!(201), 201),
        (json!(202), 202),
        (json!(202.0), 202),
        (json!(-f64::EPSILON), 0),
    ] {
        let preview = transform(&mut vec![], &schema, &create(input), None, true).unwrap();
        assert_eq!(preview["after"]["fields"]["TriggerKey"], key);
    }

    for (key, message) in [
        (json!(-1), "between 0 and 202"),
        (json!(203), "between 0 and 202"),
        (json!(3.5), "cannot be represented as Int32"),
        (
            json!(i64::from(i32::MAX) + 1),
            "cannot be represented as Int32",
        ),
        (json!("2"), "expected number"),
    ] {
        let mut full = vec![];
        let error = refusal(transform(&mut full, &schema, &create(key), None, true));
        assert!(error.contains(message), "{error}");
        assert!(full.is_empty());
    }
}

#[cfg(feature = "moonproto-diagnostics")]
#[test]
fn trigger_key_edit_preserves_saved_value_and_refuses_new_invalid_value_atomically() {
    let schema = drops_schema();
    let mut legacy = named(1, StrategyKind::DROPS, "Legacy");
    legacy.fields.insert("TriggerKey", FieldValue::Int32(203));
    let mut full = vec![legacy, named(2, StrategyKind::DROPS, "Other")];

    for fields in [
        vec![("EmulatorMode", json!(true))],
        vec![("EmulatorMode", json!(true)), ("TriggerKey", json!(203))],
    ] {
        let action = edit(vec![part(1, &fields)]);
        let preview = transform(&mut full.clone(), &schema, &action, None, true).unwrap();
        assert_eq!(
            preview["strategies"][0]["after"]["fields"]["TriggerKey"],
            203
        );
    }
    let corrected = edit(vec![part(1, &[("TriggerKey", json!(202))])]);
    let preview = transform(&mut full.clone(), &schema, &corrected, None, true).unwrap();
    assert_eq!(
        preview["strategies"][0]["after"]["fields"]["TriggerKey"],
        202
    );

    let before = full.clone();
    let invalid = edit(vec![
        part(1, &[("TriggerKey", json!(202))]),
        part(2, &[("TriggerKey", json!(203))]),
    ]);
    let error = refusal(transform(&mut full.clone(), &schema, &invalid, None, true));
    assert!(
        error.contains("strategy 2") && error.contains("between 0 and 202"),
        "{error}"
    );
    let error = apply(
        &mut full,
        Some(&schema),
        &invalid,
        &json!({}),
        &edit_time(1),
        true,
    )
    .unwrap_err();
    assert!(error.to_string().contains("nothing was sent"), "{error}");
    assert_eq!(full, before);
}

/// #1934: an AI edit dates the strategy as a hand edit does; the preview still matches at apply,
/// and neither a checkbox nor a restated default is an edit of its parameters.
#[cfg(feature = "moonproto-diagnostics")]
#[test]
fn only_a_field_edit_moves_the_shown_edit_date() {
    let schema = drops_schema();
    let mut one = named(1, StrategyKind::DROPS, "One");
    let old = FieldValue::String("2026-09-16 13:43".into());
    one.fields.insert("LastEditDate", old.clone());
    let mut two = one.clone();
    two.strategy_id = 2;
    two.fields
        .insert("StrategyName", FieldValue::String("Two".into()));
    let mut three = two.clone();
    three.strategy_id = 3;
    three
        .fields
        .insert("StrategyName", FieldValue::String("Three".into()));
    let mut full = vec![one, two, three];
    let mut checkbox = part(2, &[]);
    checkbox.checked = Some(true);
    let action = edit(vec![
        part(1, &[("EmulatorMode", json!(true))]),
        checkbox,
        // The core omitted this field because it already holds the default.
        part(3, &[("EmulatorMode", json!(false))]),
    ]);
    let preview = transform(&mut full.clone(), &schema, &action, None, true).unwrap();
    let at = edit_time(100);
    let (_, sent) = apply(&mut full, Some(&schema), &action, &preview, &at, true).unwrap();
    assert_eq!(sent.len(), 3);
    let date = |row: &StrategySnapshot| row.fields.get("LastEditDate").cloned();
    assert_eq!(date(&full[0]), Some(FieldValue::String(at.minute.into())));
    assert_eq!(date(&full[1]), Some(old.clone()));
    assert_eq!(date(&full[2]), Some(old));
}

/// Renaming through an edit of `StrategyName` is the second way to the same duplicate.
#[test]
fn edit_refuses_renaming_into_a_taken_name() {
    let mut full = core_with_manual();
    full.push(named(2, StrategyKind::MOON_HOOK, "Fast - hook"));
    let action = edit(vec![part(2, &[("StrategyName", json!("Fast - 1"))])]);
    let error = refusal(transform(&mut full, &empty_schema(), &action, None, true));
    assert!(error.contains("already used"), "{error}");
}

/// The refusal of one entry names that strategy and says the batch went nowhere: the client has
/// to know which of hundreds to fix, and that the others were not sent either.
#[test]
fn a_refused_entry_names_its_strategy_and_sends_nothing() {
    let mut full = core_with_manual();
    full.push(named(2, StrategyKind::MOON_HOOK, "Fast - hook"));
    let before = full.clone();
    let action = edit(vec![
        part(2, &[("StrategyName", json!("Fast - 1"))]),
        part(1, &[]),
    ]);
    let error = match apply(
        &mut full,
        Some(&empty_schema()),
        &action,
        &json!({}),
        &edit_time(1),
        true,
    ) {
        Ok(_) => panic!("expected a refusal"),
        // `to_string`, as the Station and the feed pass the error on: the cause must survive it.
        Err(error) => error.to_string(),
    };
    assert!(error.contains("strategy 2"), "{error}");
    assert!(error.contains("already used"), "{error}");
    assert!(error.contains("nothing was sent"), "{error}");
    assert_eq!(full, before, "a refused batch must leave the set as it was");
}

/// A strategy listed twice would let the second entry silently overwrite the first.
#[test]
fn a_strategy_listed_twice_is_refused() {
    let error = refusal(transform(
        &mut core_with_manual(),
        &empty_schema(),
        &edit(vec![part(1, &[]), part(1, &[])]),
        None,
        true,
    ));
    assert!(error.contains("listed twice"), "{error}");
}

/// An empty edit and one past the bound are refused before anything is built.
#[test]
fn a_batch_is_bounded_on_both_sides() {
    let mut full = core_with_manual();
    let empty = refusal(transform(
        &mut full,
        &empty_schema(),
        &edit(vec![]),
        None,
        true,
    ));
    assert!(empty.contains("1..500"), "{empty}");
    let many = (0..=MAX_BATCH as u64).map(|id| part(id, &[])).collect();
    let error = refusal(transform(
        &mut full,
        &empty_schema(),
        &edit(many),
        None,
        true,
    ));
    assert!(error.contains("1..500"), "{error}");
}

/// The revision stamp moves on every send; an edit that changes nothing else is no change.
#[test]
fn rows_differing_only_in_revision_hold_the_same_strategy() {
    let one = named(1, StrategyKind::MANUAL, "A");
    let mut stamped = one.clone();
    stamped.strategy_ver += 1;
    stamped.last_date += 5;
    assert!(same_content(&row(&one), &row(&stamped)));
    assert!(!same_content(
        &row(&one),
        &row(&named(1, StrategyKind::MANUAL, "B"))
    ));
}

/// Names differing only in surrounding whitespace read as one name, so they collide too.
#[test]
fn surrounding_whitespace_does_not_make_a_name_free() {
    assert!(ensure_name_free(&core_with_manual(), None, " Fast - 1 ").is_err());
}

/// A strategy's own name never blocks it, so an edit of an already-duplicated pair stays possible.
#[test]
fn a_strategy_does_not_collide_with_itself() {
    assert!(ensure_name_free(&core_with_manual(), Some(1), "Fast - 1").is_ok());
}

/// Case does not make a name free: whether the core's lookup folds case is unknown.
#[test]
fn a_name_differing_in_case_collides() {
    assert!(ensure_name_free(&core_with_manual(), None, "FAST - 1").is_err());
}

/// A genuinely different name passes, so the guard is not refusing every create.
#[test]
fn a_different_name_is_free() {
    assert!(ensure_name_free(&core_with_manual(), None, "Fast - hook").is_ok());
}

/// What goes on the wire is read from the preview: a strategy marked unchanged must not be sent
/// and its revision must not be watched, or the client is told one thing and the core gets another.
#[test]
fn only_changed_strategies_are_sent_in_the_order_listed() {
    let preview = json!({"strategies":[
        {"id":"9","unchanged":false},{"id":"4","unchanged":true},{"id":"2","unchanged":false}]});
    assert_eq!(changed_ids(&preview), vec![9, 2]);
}

/// A missing live default cannot be filled from a name, type, or public documentation default.
#[test]
fn selected_values_keep_saved_defaults_unknown_and_applicability_separate() {
    let mut row = json!({"id":"18446744073709551615","pending_edit":true,"fields":{
        "HookTimeFrame":10,"HiddenSaved":"18446744073709551615","CoinsBlackList":"A,B"}});
    let fields = [
        "hooktimeframe",
        "HiddenSaved",
        "PumpVolEMA",
        "EmulatorMode",
        "OtherKind",
        "UnknownField",
        "HOOKTIMEFRAME",
    ]
    .map(str::to_owned);
    select_fields(&mut row, &fields, |name| {
        Some(match name {
            "HiddenSaved" | "OtherKind" => Some((false, Some(json!(0)))),
            "PumpVolEMA" => Some((true, Some(json!(2)))),
            "EmulatorMode" => Some((true, None)),
            "hooktimeframe" => Some((true, Some(json!(2)))),
            _ => None,
        })
    });
    assert_eq!(
        row["fields"],
        json!({"HookTimeFrame":10,"HiddenSaved":"18446744073709551615"})
    );
    assert_eq!(
        row["absent_fields"],
        json!(["PumpVolEMA", "EmulatorMode", "OtherKind", "UnknownField"])
    );
    assert_eq!(row["field_status"]["PumpVolEMA"]["schema_default"], 2);
    assert_eq!(
        row["field_status"]["PumpVolEMA"]["value_origin"],
        "schema_default_candidate"
    );
    assert_eq!(
        row["field_status"]["EmulatorMode"]["unknown_reason"],
        "default_not_supplied"
    );
    assert!(
        row["field_status"]["EmulatorMode"]
            .get("schema_default")
            .is_none()
    );
    assert_eq!(
        row["field_status"]["OtherKind"]["value_origin"],
        "not_applicable"
    );
    assert_eq!(
        row["field_status"]["UnknownField"]["unknown_reason"],
        "field_not_in_schema"
    );
    assert_eq!(
        row["field_status"]["HiddenSaved"]["value_origin"],
        "saved_core_snapshot"
    );
    assert_eq!(row["field_status"]["HiddenSaved"]["applicable"], false);
    assert!(
        row["field_status"]["HiddenSaved"]
            .get("schema_discrepancy")
            .is_some()
    );
    assert_eq!(row["field_status"].as_object().unwrap().len(), 6);
    assert_eq!(row["id"], "18446744073709551615");
    assert_eq!(row["pending_edit"], true);
}

/// A successful saved-value read must survive a core that has not supplied its schema yet.
#[test]
fn selected_read_without_schema_preserves_values_and_leaves_absence_unknown() {
    let mut row = json!({"fields":{"StopLoss":0.0,"AutoBuy":false,"SellPrice":0.3}});
    select_fields(
        &mut row,
        &[
            "stoploss".into(),
            "AUTOBUY".into(),
            "AutoBuy".into(),
            "EmulatorMode".into(),
        ],
        |_| None,
    );
    assert_eq!(row["fields"], json!({"StopLoss":0.0,"AutoBuy":false}));
    for field in ["StopLoss", "AutoBuy"] {
        assert_eq!(
            row["field_status"][field]["value_origin"],
            "saved_core_snapshot"
        );
        assert!(row["field_status"][field]["applicable"].is_null());
        assert!(row["field_status"][field]["effective"].is_null());
    }
    assert_eq!(row["field_status"].as_object().unwrap().len(), 3);
    assert_eq!(row["absent_fields"], json!(["EmulatorMode"]));
    assert_eq!(
        row["field_status"]["EmulatorMode"]["unknown_reason"],
        "schema_unavailable"
    );
}

/// Lexical discovery filters before paging and projects only the returned rows, never all choices.
#[test]
fn schema_selection_pages_filtered_names_and_signals_end() {
    let fields: Vec<_> = (0..53)
        .map(|n| format!("Hook{n}"))
        .chain(["CommonFilter".into()])
        .collect();
    let projected = std::cell::Cell::new(0);
    let page = |name, prefix, offset| {
        schema_page(
            fields.iter().filter(|f| field_matches(f, name, prefix)),
            offset,
            |field| {
                projected.set(projected.get() + 1);
                json!({"name":field})
            },
        )
    };
    let first = page(None, Some("hOoK"), 0);
    assert_eq!(first["fields"].as_array().unwrap().len(), 50);
    assert_eq!(first["matched_fields"], 53);
    assert_eq!(first["has_more"], true);
    assert_eq!(
        projected.replace(0),
        50,
        "dynamic choices must be evaluated only for this page"
    );
    let end = page(None, Some("Hook"), 50);
    assert_eq!(end["returned_count"], 3);
    assert_eq!(end["next_offset"], 53);
    assert_eq!(end["has_more"], false);
    assert_eq!(projected.replace(0), 3);
    let beyond = page(None, Some("Hook"), 100);
    assert_eq!(beyond["next_offset"], 100);
    assert_eq!(beyond["returned_count"], 0);
    assert_eq!(beyond["matched_fields"], 53);
    assert_eq!(beyond["has_more"], false);
    assert_eq!(projected.replace(0), 0);
    assert_eq!(page(Some("Hook"), None, 0)["matched_fields"], 0);
    assert_eq!(projected.replace(0), 0);
    assert_eq!(page(Some("hOoK2"), None, 0)["returned_count"], 1);
    assert_eq!(
        projected.get(),
        1,
        "an exact read must not project other fields"
    );
}

/// Nonfinite numeric defaults serialize to null; a supplied null is still unknown, not a candidate.
#[test]
fn null_default_projection_stays_unknown_while_saved_null_is_preserved() {
    for default in [
        None,
        Some(Value::Null),
        Some(json!(f64::NAN)),
        Some(json!(f64::INFINITY)),
        Some(json!(f64::NEG_INFINITY)),
    ] {
        let mut row = json!({"fields":{"SavedNull":null}});
        select_fields(
            &mut row,
            &["SavedNull".into(), "MissingNonfinite".into()],
            |_| Some(Some((true, default.clone()))),
        );
        assert!(row["fields"]["SavedNull"].is_null());
        assert_eq!(
            row["field_status"]["SavedNull"]["value_origin"],
            "saved_core_snapshot"
        );
        assert_eq!(
            row["field_status"]["MissingNonfinite"]["value_origin"],
            "unknown"
        );
        assert_eq!(
            row["field_status"]["MissingNonfinite"]["unknown_reason"],
            if default.is_some() {
                "default_not_representable"
            } else {
                "default_not_supplied"
            }
        );
        assert!(
            row["field_status"]["MissingNonfinite"]
                .get("schema_default")
                .is_none()
        );
    }
}

#[test]
fn strategy_page_distinguishes_full_final_page_next_and_stale_id() {
    let page = |count, offset| strategy_page(0..count, false, offset, true, |n| json!(n)).unwrap();
    assert_eq!(page(50, 0)["has_more"], false);
    assert_eq!(page(51, 0)["has_more"], true);
    assert_eq!(page(51, 50)["strategies"], json!([50]));
    assert_eq!(page(50, 50)["next_offset"], 50);
    assert_eq!(page(50, 51)["has_more"], false);
    let stale = strategy_page(0..0, true, 0, true, |n| json!(n)).unwrap_err();
    assert!(stale.to_string().contains("same core"));
}

#[test]
fn runtime_membership_has_connection_scoped_evidence_independent_of_selection() {
    assert_eq!(
        super::activity(Some(&[1, 4]), Some(true), 4),
        (Some(true), "active_strategy_ids")
    );
    assert_eq!(
        super::activity(Some(&[]), Some(true), 4),
        (Some(false), "active_strategy_ids")
    );
    assert_eq!(
        super::activity(None, Some(false), 4),
        (Some(false), "global_engine_stopped")
    );
    assert_eq!(
        super::activity(None, Some(true), 4),
        (None, "membership_unavailable")
    );
    assert_eq!(
        super::activity(None, None, 4),
        (None, "membership_unavailable")
    );
}

#[test]
fn retained_membership_or_stopped_engine_after_reconnect_is_unknown() {
    for members in [Some(&[4][..]), Some(&[][..]), None] {
        let mut row = json!({"checked":false});
        super::annotate_runtime(
            &mut row,
            members,
            Some(false),
            4,
            true,
            RuntimeEvidence::Unverified,
        );
        assert_eq!(row["active"], Value::Null);
        assert_eq!(row["active_source"], "awaiting_current_runtime");
        assert_eq!(row["checked"], false);
        assert_eq!(row["pending_edit"], true);
        super::annotate_runtime(
            &mut row,
            members,
            Some(false),
            4,
            true,
            RuntimeEvidence::Current,
        );
        assert_eq!(row["active"], members.is_some_and(|ids| ids.contains(&4)));
    }
}

#[test]
fn retained_snapshot_presence_cannot_admit_a_same_or_changed_edit() {
    for checked in [true, false] {
        let action: Action = serde_json::from_value(json!({
            "kind":"strategy_edit","edits":[{"id":"7","checked":checked}]
        }))
        .unwrap();
        assert!(
            super::super::require_strategy_edit_base(&action, false)
                .unwrap_err()
                .to_string()
                .contains("saved strategy state is unverified")
        );
        assert!(super::super::require_strategy_edit_base(&action, true).is_ok());
    }
    let missing = strategy_page(0..0, true, 0, false, |n| json!(n)).unwrap_err();
    assert!(
        missing
            .to_string()
            .contains("current saved state is unknown")
    );
}

/// After a link blip a terminal keeps its client and the core may repeat nothing: the process's
/// last report is still an answer, but under its own name, and "never reported" stays unknown.
#[test]
fn a_report_retained_across_a_link_resume_is_labelled_as_such() {
    let mut row = json!({"checked":true});
    for (members, engine, active, source) in [
        (
            Some(&[4][..]),
            None,
            json!(true),
            "last_report_before_link_resume",
        ),
        (
            Some(&[][..]),
            None,
            json!(false),
            "last_report_before_link_resume",
        ),
        (
            None,
            Some(false),
            json!(false),
            "last_report_before_link_resume",
        ),
        (None, None, Value::Null, "membership_unavailable"),
    ] {
        super::annotate_runtime(
            &mut row,
            members,
            engine,
            4,
            false,
            RuntimeEvidence::Retained,
        );
        assert_eq!(row["active"], active);
        assert_eq!(row["active_source"], source);
    }
}

#[test]
fn a_bad_folder_on_an_unedited_row_names_its_owner() {
    let mut full = core_with_manual();
    let mut other = named(27, StrategyKind::MANUAL, "second");
    other.path = "A//B".into();
    full.push(other);
    let error = validate_paths(&full).unwrap_err().to_string();
    assert!(
        error.contains("strategy 27") && error.contains("empty folder name"),
        "{error}"
    );
    full[1].path = "A/B".into();
    validate_paths(&full).unwrap();
}
