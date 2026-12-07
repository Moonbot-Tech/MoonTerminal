//! Section paste planning and «Add Chapter» joining.

use super::{SectionPastePlan, append_section, plan_section_paste};
use crate::strategies::tree::ops::moonbot_text::PartialClip;
use moon_core::feed::{SchemaField, SchemaFieldUi, SchemaSection};

fn field(name: &str, type_name: &str) -> SchemaField {
    SchemaField {
        name: name.into(),
        type_name: type_name.into(),
        ui: SchemaFieldUi::Edit,
        picklist: vec![],
        default: None,
    }
}

fn clip(chapters: &str, fields: &[(&str, &str)]) -> PartialClip {
    PartialClip {
        chapters: chapters.into(),
        fields: fields
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect(),
    }
}

/// A destination kind with a name, a stop section and a filter, but no `SellPrice`.
fn sections() -> Vec<SchemaSection> {
    vec![
        SchemaSection {
            title: "Main".into(),
            fields: vec![
                field("StrategyName", "String"),
                field("SignalType", "String"),
            ],
        },
        SchemaSection {
            title: "Stops".into(),
            fields: vec![
                field("UseStopLoss", "Bool"),
                field("StopLoss", "Double"),
                field("MaxLatency", "Int32"),
            ],
        },
    ]
}

#[test]
fn a_paste_stages_what_differs_under_the_schema_spelling() {
    let pasted = clip(
        "Stops",
        &[
            ("usestoploss", "YES"),
            ("StopLoss", "-2.5000"),
            ("MaxLatency", "30k"),
        ],
    );
    let live = |f: &SchemaField| match f.name.as_str() {
        "UseStopLoss" => "No".to_string(),
        "StopLoss" => "-2.5".to_string(),
        _ => "0".to_string(),
    };
    assert_eq!(
        plan_section_paste(&pasted, &sections(), live),
        SectionPastePlan {
            stage: vec![
                ("UseStopLoss".into(), "Yes".into()),
                ("MaxLatency".into(), "30000".into()),
            ],
            same: vec!["StopLoss".into()],
            skipped: vec![],
        }
    );
}

#[test]
fn identity_fields_are_never_pasted_and_foreign_fields_are_counted() {
    // MoonBot's «Main» chapter carries the name and kind; pasting them would rename the target.
    let pasted = clip(
        "Main, Sell order",
        &[
            ("StrategyName", "Donor"),
            ("SignalType", "Volumes"),
            ("LastEditDate", "2026-12-01 10:00"),
            ("SellPrice", "1.2"),
            ("StopLoss", "abc"),
        ],
    );
    let plan = plan_section_paste(&pasted, &sections(), |_| String::new());
    assert!(plan.stage.is_empty() && plan.same.is_empty());
    assert_eq!(plan.skipped, ["SellPrice", "StopLoss"]);
}

#[test]
fn add_chapter_joins_once_and_keeps_the_first_value() {
    let first = clip("Stops", &[("StopLoss", "-1")]);
    let joined = append_section(
        first.clone(),
        clip("Sell order", &[("stoploss", "-9"), ("SellPrice", "1.2")]),
    )
    .expect("a new section joins");
    assert_eq!(joined.chapters, "Stops, Sell order");
    assert_eq!(
        joined.fields,
        clip("", &[("StopLoss", "-1"), ("SellPrice", "1.2")]).fields
    );
    assert!(
        append_section(joined, clip("stops", &[("StopLoss", "-3")])).is_none(),
        "a section already on the clipboard is not added twice"
    );
}
