use super::super::{apply, transform};
use super::*;
use crate::automation::{Action, StrategyFieldEdit};
use moon_strategy_ops::recording::golden::edit_time;
use moonproto::{FieldValue, StrategyFields, StrategySnapshot};

fn str8(buffer: &mut Vec<u8>, value: &str) {
    buffer.push(value.len() as u8);
    buffer.extend_from_slice(value.as_bytes());
}

fn schema(offer: Option<&str>) -> StrategySchema {
    schema_of(
        &[
            (StrategyKind::MOON_STRIKE, "MoonStrike"),
            (StrategyKind::WATCHER, "Watcher"),
        ],
        offer,
    )
}

/// A schema of two kinds: the `Wall` fields belong to the first and the `Watch` fields to the
/// second.
fn schema_of(kinds: &[(StrategyKind, &str); 2], offer: Option<&str>) -> StrategySchema {
    let mut bytes = vec![1, 2];
    for (kind, name) in kinds {
        bytes.push(kind.ordinal());
        str8(&mut bytes, name);
    }
    let fields = [
        ("StrategyName", 5, 3, None),
        ("SignalType", 5, 3, offer),
        ("WallSize", 4, 1, None),
        ("WallSpread", 4, 1, None),
        ("RedWall", 1, 1, None),
        ("WatchDirection", 5, 2, Some("All|OnlyOpen")),
        ("WatchPriceDeviation", 4, 2, None),
        ("AutoSell", 1, 1, None),
    ];
    bytes.extend_from_slice(&(fields.len() as u16).to_le_bytes());
    for (name, ty, visibility, choices) in fields {
        str8(&mut bytes, name);
        bytes.extend_from_slice(&[ty, if choices.is_some() { 0x12 } else { 0 }, visibility]);
        if let Some(choices) = choices {
            bytes.extend_from_slice(&(choices.len() as u16).to_le_bytes());
            bytes.extend_from_slice(choices.as_bytes());
        }
    }
    StrategySchema::parse_plain(&bytes).expect("valid SDK fixture schema")
}

fn create(kind: StrategyKind, fields: &[(&str, Value)]) -> Action {
    Action::StrategyCreate {
        strategy_kind: kind.ordinal(),
        name: "fixture".into(),
        path: String::new(),
        fields: fields
            .iter()
            .map(|(name, value)| ((*name).into(), value.clone()))
            .collect(),
    }
}

#[test]
fn offered_detail_and_admission_use_the_same_live_picklist() {
    let a = schema(Some("MoonStrike"));
    let b = schema(Some("Watcher"));
    let unknown = schema(None);
    let kind = StrategyKind::MOON_STRIKE;
    let view = |schema: &StrategySchema, kind| {
        compact_schema(schema, "kind", Some(kind), None, &[], true, |_| Value::Null).unwrap()
    };
    assert_eq!(
        kind_list(&a, "offered", true),
        json!([{"id":kind.ordinal(),"name":"MoonStrike","availability":"offered"}])
    );
    assert_eq!(
        view(&b, kind.ordinal())["kind"]["availability"],
        "unavailable"
    );
    assert_eq!(
        view(&unknown, kind.ordinal())["kind"]["availability"],
        "unknown"
    );
    let action = create(
        kind,
        &[
            ("WallSize", json!(3000)),
            ("RedWall", json!(true)),
            ("WallSpread", json!(0.4)),
        ],
    );
    let preview = transform(&mut vec![], &a, &action, None, true).unwrap();
    assert_eq!(kind_list(&a, "offered", false), json!([]));
    assert_eq!(
        kind_list(&a, "defined", false)[0]["availability"],
        "unknown"
    );
    assert!(
        apply(
            &mut vec![],
            Some(&a),
            &action,
            &preview,
            &edit_time(100),
            false
        )
        .is_err()
    );
    assert!(
        apply(
            &mut vec![],
            Some(&b),
            &action,
            &preview,
            &edit_time(100),
            true
        )
        .is_err()
    );
    assert!(
        apply(
            &mut vec![],
            Some(&unknown),
            &action,
            &preview,
            &edit_time(100),
            true
        )
        .is_err()
    );
    assert!(
        transform(
            &mut vec![],
            &a,
            &create(kind, &[("SignalType", json!("Watcher"))]),
            None,
            true
        )
        .is_err()
    );
    for (schema, qualified) in [(&unknown, true), (&a, false)] {
        let error = transform(&mut vec![], schema, &action, None, qualified).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("availability of strategy kind MoonStrike is unknown")
        );
    }
}

#[test]
fn ordinary_discovery_counts_unavailable_kinds_without_naming_them() {
    let configured = schema(Some("Watcher"));
    let view = |schema: &StrategySchema, view, current| {
        compact_schema(schema, view, None, None, &[], current, |_| Value::Null).unwrap()
    };
    let ordinary = view(&configured, "offered", true);
    assert_eq!(ordinary["kinds"][0]["name"], "Watcher");
    assert_eq!(ordinary["kinds"].as_array().unwrap().len(), 1);
    assert_eq!(ordinary["unavailable_count"], 1);
    assert!(!ordinary.to_string().contains("MoonStrike"));

    let expanded = view(&configured, "unavailable", true);
    assert_eq!(expanded["kinds"].as_array().unwrap().len(), 1);
    assert_eq!(
        expanded["kinds"][0],
        json!({"id":13,"name":"MoonStrike","availability":"unavailable",
        "reason":"MoonStrike is an individual permission granted by a Moonbot administrator."})
    );
    let named = compact_schema(
        &configured,
        "kind",
        None,
        Some("moonstrike"),
        &[],
        true,
        |_| Value::Null,
    )
    .unwrap();
    assert_eq!(named["kind"], expanded["kinds"][0]);
    assert!(
        transform(
            &mut vec![],
            &configured,
            &create(StrategyKind::MOON_STRIKE, &[]),
            None,
            true
        )
        .unwrap_err()
        .to_string()
        .contains("granted by a Moonbot administrator")
    );

    let enabled = view(&schema(Some("MoonStrike|Watcher")), "offered", true);
    assert_eq!(enabled["kinds"][0]["name"], "MoonStrike");
    assert!(enabled.get("unavailable_count").is_none());
    for (schema, qualified) in [(&configured, false), (&schema(None), true)] {
        let ordinary = view(schema, "offered", qualified);
        let expanded = view(schema, "unavailable", qualified);
        assert!(ordinary.get("unavailable_count").is_none());
        assert_eq!(expanded["offer_coverage"]["status"], "unknown");
        assert_eq!(expanded["kinds"], json!([]));
    }
}

/// The internal kind leaves no trace in any reply, not even when the core offers it, and a client
/// that knows its name or number is answered as for a kind the core never defined.
#[test]
fn an_internal_kind_is_answered_as_undefined() {
    let kinds = [
        (StrategyKind::CHART_WALL, "ChartWall"),
        (StrategyKind::WATCHER, "Watcher"),
    ];
    for offer in [Some("Watcher"), Some("ChartWall|Watcher"), None] {
        let schema = schema_of(&kinds, offer);
        for view in ["offered", "defined", "unavailable"] {
            let reply =
                compact_schema(&schema, view, None, None, &[], true, |_| Value::Null).unwrap();
            assert!(!reply.to_string().contains("ChartWall"), "{reply}");
            assert!(reply.get("unavailable_count").is_none(), "{reply}");
        }
        for (id, name) in [(Some(19), None), (None, Some("chartwall"))] {
            let error =
                compact_schema(&schema, "kind", id, name, &[], true, |_| Value::Null).unwrap_err();
            assert!(error.to_string().contains("not defined"), "{error}");
        }
        let error = transform(
            &mut vec![],
            &schema,
            &create(StrategyKind::CHART_WALL, &[]),
            None,
            true,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "unknown strategy kind");
    }

    let schema = schema_of(&kinds, Some("ChartWall|Watcher"));
    let asked = ["SignalType".into(), "WallSize".into()];
    let fields = compact_schema(&schema, "kind", None, Some("Watcher"), &asked, true, |_| {
        Value::Null
    })
    .unwrap();
    assert_eq!(fields["fields"][0]["static_choices"], json!(["Watcher"]));
    assert_eq!(fields["fields"][1]["status"], "unknown_field");
    // The field listing without a view reads the same helpers.
    let field = |name| schema.field(name).unwrap();
    assert!(!field_is_shown(field("WallSize")));
    assert!(field_is_shown(field("StrategyName")));
    assert_eq!(visible_kinds(field("StrategyName")), [23]);
}

#[test]
fn actual_choice_validation_preserves_a_legacy_value_and_same_kind_restatement() {
    let watcher = StrategyKind::WATCHER;
    let a = schema(Some("MoonStrike"));
    let b = schema(Some("Watcher"));
    assert!(
        transform(
            &mut vec![],
            &b,
            &create(watcher, &[("WatchDirection", json!("OnlyOpne"))]),
            None,
            true
        )
        .is_err()
    );
    let selected = compact_schema(
        &b,
        "kind",
        Some(watcher.ordinal()),
        None,
        &[
            "WatchDirection".into(),
            "AutoSell".into(),
            "NoSuchField".into(),
        ],
        true,
        |_| Value::Null,
    )
    .unwrap();
    assert_eq!(
        selected["fields"][0]["static_choices"],
        json!(["All", "OnlyOpen"])
    );
    assert_eq!(selected["fields"][1]["status"], "inapplicable");
    assert_eq!(selected["fields"][2]["status"], "unknown_field");
    let mut fields = StrategyFields::new();
    fields.insert("StrategyName", FieldValue::String("old".into()));
    fields.insert("SignalType", FieldValue::String("Watcher".into()));
    fields.insert("WatchDirection", FieldValue::String("legacy".into()));
    let full = vec![StrategySnapshot::new(1, 1, 0, false, watcher, "", fields)];
    let action = Action::StrategyEdit {
        edits: vec![StrategyFieldEdit {
            id: 1,
            fields: [
                ("SignalType".into(), json!("Watcher")),
                ("WatchDirection".into(), json!("legacy")),
            ]
            .into(),
            checked: Some(true),
            path: None,
        }],
        apply_to_orders: false,
    };
    assert!(transform(&mut full.clone(), &a, &action, None, true).is_ok());
    let preview = transform(&mut full.clone(), &a, &action, None, false).unwrap();
    assert!(crate::automation::require_strategy_edit_base(&action, false).is_err());
    assert!(crate::automation::require_strategy_edit_base(&action, true).is_ok());
    assert!(
        apply(
            &mut full.clone(),
            Some(&a),
            &action,
            &preview,
            &edit_time(100),
            false
        )
        .is_ok()
    );

    let change = Action::StrategyEdit {
        edits: vec![StrategyFieldEdit {
            id: 1,
            fields: [("SignalType".into(), json!("MoonStrike"))].into(),
            checked: None,
            path: None,
        }],
        apply_to_orders: false,
    };
    let preview = transform(&mut full.clone(), &a, &change, None, true).unwrap();
    let error = transform(&mut full.clone(), &a, &change, None, false).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("availability of strategy kind MoonStrike is unknown")
    );
    assert!(
        apply(
            &mut full.clone(),
            Some(&a),
            &change,
            &preview,
            &edit_time(100),
            false
        )
        .is_err()
    );
    let mut changed = full;
    assert!(
        apply(
            &mut changed,
            Some(&b),
            &change,
            &preview,
            &edit_time(100),
            true
        )
        .is_err()
    );
    assert_eq!(changed[0].kind(), watcher);
}

/// A kind card must lead to every visible control without a guessed name or a full schema scan.
#[test]
fn kind_sections_cover_all_visible_fields_in_selector_sized_batches() {
    let moonshot = StrategyKind::MOON_SHOT.ordinal();
    let manual = StrategyKind::MANUAL.ordinal();
    let control = |ordinal| match ordinal {
        id if id == moonshot => "MShotPrice".to_owned(),
        id if id == manual => "StopLoss".to_owned(),
        _ => format!("Control{ordinal}"),
    };
    let extra: Vec<_> = (0..64).map(|i| format!("MShotFixture{i}")).collect();
    let mut bytes = vec![1, 23];
    for ordinal in 1..=23 {
        bytes.push(ordinal);
        str8(&mut bytes, &format!("Kind{ordinal}"));
    }
    let mut field_count = 0u16;
    let mut field_bytes = Vec::new();
    let mut field = |name: &str, visible: [u8; 3], title: Option<&str>, default: Option<f64>| {
        field_count += 1;
        str8(&mut field_bytes, name);
        let flags = (u8::from(title.is_some()) << 2) | (u8::from(default.is_some()) << 6);
        field_bytes.extend_from_slice(&[4, flags]);
        if let Some(title) = title {
            str8(&mut field_bytes, title);
        }
        if let Some(default) = default {
            field_bytes.extend_from_slice(&default.to_le_bytes());
        }
        field_bytes.extend_from_slice(&visible);
    };
    field("OrderSize", [255, 255, 127], Some("Orders"), None);
    for ordinal in 1..=23 {
        let index = usize::from(ordinal - 1);
        let mut visible = [0; 3];
        visible[index / 8] = 1 << (index % 8);
        if ordinal == moonshot {
            // The marker is hidden for all kinds, but its chapter still groups visible controls.
            field("MoonShotLayout", [0; 3], Some("MoonShot Setup"), None);
            field(&control(ordinal), visible, None, Some(2.5));
            for name in &extra {
                field(name, visible, None, None);
            }
        } else {
            field(&control(ordinal), visible, Some("Setup"), None);
        }
    }
    bytes.extend_from_slice(&field_count.to_le_bytes());
    bytes.extend_from_slice(&field_bytes);
    let schema = StrategySchema::parse_plain(&bytes).unwrap();

    // The internal kind has no card.
    for ordinal in (1..=23).filter(|&ordinal| !strategy_kind_is_hidden(ordinal)) {
        let read = |fields: &[String]| {
            compact_schema(&schema, "kind", Some(ordinal), None, fields, false, |_| {
                Value::Null
            })
            .unwrap()
        };
        let card = read(&[]);
        assert!(card["detector_fields"].is_array(), "kind {ordinal}");
        assert_eq!(card["sections_coverage"], "retained_schema_unverified");
        assert_eq!(card["common_fields"]["order"], json!(["OrderSize"]));
        assert_eq!(card["sections"][0]["section"], "Orders");
        assert_eq!(
            card["sections"][1]["section"],
            if ordinal == moonshot {
                "MoonShot Setup"
            } else {
                "Setup"
            }
        );
        let sections = card["sections"].as_array().unwrap();
        let mut found = Vec::new();
        for section in sections {
            let batches = section["fields_read"].as_array().unwrap();
            let mut section_size = 0;
            for batch in batches {
                let fields: Vec<String> = serde_json::from_value(batch.clone()).unwrap();
                assert!((1..=64).contains(&fields.len()));
                section_size += fields.len();
                let reply = read(&fields);
                assert!(reply.get("sections").is_none());
                let details = reply["fields"].as_array().unwrap();
                assert_eq!(details.len(), fields.len());
                for (detail, name) in details.iter().zip(fields) {
                    assert_eq!(detail["name"], name);
                    assert_eq!(detail["type"], "Double");
                    assert_eq!(detail["choice_coverage"], "retained_schema_unverified");
                    let default = if name == "MShotPrice" {
                        json!(2.5)
                    } else {
                        Value::Null
                    };
                    assert_eq!(detail["schema_default_candidate"], default);
                    found.push(name);
                }
            }
            assert_eq!(section["fields"], section_size);
        }
        let mut expected = vec!["OrderSize".to_owned(), control(ordinal)];
        if ordinal == moonshot {
            assert_eq!(card["detector_fields"], json!([]));
            expected.extend(extra.iter().cloned());
            assert_eq!(sections[1]["fields_read"].as_array().unwrap().len(), 2);
        }
        assert_eq!(found, expected, "kind {ordinal}");
        assert_eq!(
            card["trigger_prerequisites"]["requires"],
            "Autotrading or global EmulatorMode"
        );
        assert!(card["trigger_prerequisites"]["effective"].is_null());
        if ordinal == manual {
            assert_eq!(card["manual_workflow"]["action_kind"], "order_place");
            assert_eq!(card["manual_workflow"]["strategy_selector"], "strategy_id");
            assert_eq!(
                card["trigger_prerequisites"]["applies_to"],
                "optional_trigger_key_activation"
            );
        } else {
            assert!(card.get("manual_workflow").is_none());
        }
    }
}

/// WatchPriceDeviation belongs in both the Watcher shortcut and its applicable editor section.
#[test]
fn watcher_card_discloses_price_deviation() {
    let view = compact_schema(
        &schema(Some("Watcher")),
        "kind",
        None,
        Some("watcher"),
        &[],
        true,
        |_| Value::Null,
    )
    .unwrap();
    assert_eq!(view["sections_coverage"], "current_schema");
    assert_eq!(
        view["sections"][0]["fields_read"],
        json!([[
            "StrategyName",
            "SignalType",
            "WatchDirection",
            "WatchPriceDeviation"
        ]])
    );
    assert_eq!(view["detector_fields"][1]["name"], "WatchPriceDeviation");
    assert_eq!(view["detector_fields"][1]["type"], "Double");
    assert!(view["detector_fields"][1]["schema_default_candidate"].is_null());
    assert!(view["detector_runtime"]["subscription"].is_null());
}
