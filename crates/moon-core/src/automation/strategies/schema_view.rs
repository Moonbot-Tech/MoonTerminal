//! The live kind picklist serves discovery and edit admission. The SDK editor layout
//! provides the index into exact-field reads for each kind.

use anyhow::{Context, Result, ensure};
use moonproto::{MoonStateSnapshot, StrategyFieldUiKind, StrategyKind, StrategySchema};
use serde_json::{Value, json};

use super::value;

fn offered(schema: &StrategySchema) -> Option<&[String]> {
    let field = schema.field("SignalType")?;
    let choices = &field.static_picklist;
    (!choices.is_empty()
        && choices
            .iter()
            .all(|choice| schema.kinds.iter().any(|kind| &kind.name == choice)))
    .then_some(choices)
}

fn availability(schema: &StrategySchema, name: &str, current: bool) -> &'static str {
    match current.then(|| offered(schema)).flatten() {
        Some(choices) if choices.iter().any(|choice| choice == name) => "offered",
        Some(_) => "unavailable",
        None => "unknown",
    }
}

pub(super) fn pick_kind(
    schema: &StrategySchema,
    kind: StrategyKind,
    current: bool,
) -> Result<Value> {
    let name = schema
        .kind_name_for_strategy_kind(kind)
        .context("unknown strategy kind")?;
    let status = availability(schema, name, current);
    ensure!(
        status != "unavailable",
        "strategy kind {name} is unavailable on this core (live SignalType picklist excludes it; reason unknown)"
    );
    ensure!(
        status == "offered",
        "availability of strategy kind {name} is unknown; read strategy_schema with view=offered for this core before preparing a create or kind change"
    );
    Ok(
        json!({"kind":kind.ordinal(),"name":name,"availability":status,
        "source":"core_schema.SignalType.static_picklist",
        "coverage":offer_coverage(schema, current)}),
    )
}

pub(super) fn check_static_choice(
    field: &moonproto::StrategySchemaField,
    requested: &str,
    saved: Option<&moonproto::FieldValue>,
) -> Result<()> {
    if field.name != "SignalType"
        && field.ui_kind == StrategyFieldUiKind::Combo
        && field.dynamic_picklist.is_none()
        && !field.static_picklist.is_empty()
        && !matches!(saved, Some(moonproto::FieldValue::String(text)) if text == requested)
    {
        ensure!(
            field
                .static_picklist
                .iter()
                .any(|choice| choice == requested),
            "{} requires an exact live choice: {}",
            field.name,
            field.static_picklist.join(" | ")
        );
    }
    Ok(())
}

fn kind_status(id: u8, name: &str, status: &str) -> Value {
    let mut row = json!({"id":id,"name":name,"availability":status});
    if status != "offered" {
        // The wire's kind table and picklist carry no reason or core INI values.
        row["reason"] = json!("unknown");
    }
    row
}

pub(super) fn kind_list(schema: &StrategySchema, view: &str, current: bool) -> Value {
    json!(
        schema
            .kinds
            .iter()
            .filter_map(|kind| {
                let status = availability(schema, &kind.name, current);
                (view == "defined" || view == status)
                    .then(|| kind_status(kind.ordinal(), &kind.name, status))
            })
            .collect::<Vec<_>>()
    )
}

/// Only claim a count when the core has supplied a qualified picklist.
pub(super) fn add_unavailable_count(result: &mut Value, schema: &StrategySchema, current: bool) {
    if let Some(choices) = current.then(|| offered(schema)).flatten() {
        let count = schema
            .kinds
            .iter()
            .filter(|kind| !choices.contains(&kind.name))
            .count();
        if count > 0 {
            result["unavailable_count"] = json!(count);
        }
    }
}

pub(super) fn offer_coverage(schema: &StrategySchema, current: bool) -> Value {
    if !current {
        json!({"status":"unknown","reason":"schema was not qualified on this connection"})
    } else if offered(schema).is_some() {
        json!({"status":"known","source":"core_schema.SignalType.static_picklist"})
    } else {
        json!({"status":"unknown","reason":"no qualified SignalType picklist"})
    }
}

pub(in crate::automation) fn catalogue_unknown(view: &str, reason: &str) -> Result<Value> {
    ensure!(
        matches!(view, "offered" | "defined" | "unavailable"),
        "strategy definition unavailable: {reason}"
    );
    Ok(
        json!({"format_version":null,"schema_revision":null,"kinds":[],
        "offer_coverage":{"status":"unknown","reason":reason}}),
    )
}

pub(in crate::automation) fn compact_view(
    snapshot: &MoonStateSnapshot,
    view: &str,
    kind: Option<u8>,
    kind_name: Option<&str>,
    names: &[String],
    current: bool,
) -> Result<Value> {
    let Some(schema) = snapshot.strats().strategy_schema() else {
        return catalogue_unknown(view, "no decoded strategy schema was observed");
    };
    let mut view = compact_schema(schema, view, kind, kind_name, names, current, |field| {
        field
            .dynamic_picklist
            .as_ref()
            .map(|list| json!(list.values_from_snapshots(snapshot.strategy_snapshots())))
            .unwrap_or_default()
    })?;
    view["schema_revision"] = json!(snapshot.strats().strategy_schema_revision().to_string());
    Ok(view)
}

/// Project the selected definition using the schema's visibility and editor layout.
fn compact_schema(
    schema: &StrategySchema,
    view: &str,
    kind: Option<u8>,
    kind_name: Option<&str>,
    names: &[String],
    current: bool,
    dynamic_choices: impl Fn(&moonproto::StrategySchemaField) -> Value,
) -> Result<Value> {
    if matches!(view, "offered" | "defined" | "unavailable") {
        ensure!(
            kind.is_none() && kind_name.is_none() && names.is_empty(),
            "use view=kind with strategy_kind or strategy_kind_name to select a kind or fields"
        );
        let mut result = json!({"format_version":schema.format_version,"kinds":kind_list(schema, view, current),
            "offer_coverage":offer_coverage(schema, current)});
        if view == "offered" {
            add_unavailable_count(&mut result, schema, current);
        }
        return Ok(result);
    }
    ensure!(view == "kind", "unknown strategy schema view");
    let definition = match (kind, kind_name) {
        (Some(id), None) => schema.kinds.iter().find(|kind| kind.ordinal() == id),
        (None, Some(name)) => schema
            .kinds
            .iter()
            .find(|kind| kind.name.eq_ignore_ascii_case(name)),
        _ => {
            anyhow::bail!("view=kind requires exactly one of strategy_kind and strategy_kind_name")
        }
    }
    .context("strategy kind not defined in this core schema")?;
    let kind = definition.kind();
    let name = definition.name.as_str();
    let status = availability(schema, name, current);
    let mut result = json!({"format_version":schema.format_version,"kind":kind_status(kind.ordinal(), name, status),
        "offer_coverage":offer_coverage(schema, current)});
    let coverage = if current {
        "current_schema"
    } else {
        "retained_schema_unverified"
    };
    let describe = |field: &moonproto::StrategySchemaField| {
        json!({"name":field.name,
        "type":field.type_id.name(),"schema_default_candidate":field.default_value.as_ref().map(value),
        "static_choices":field.static_picklist,"choice_coverage":coverage,
        "dynamic_choices":dynamic_choices(field)})
    };
    if !names.is_empty() {
        result["fields"] = json!(
            names
                .iter()
                .map(|asked| {
                    match schema
                        .fields
                        .iter()
                        .find(|field| field.name.eq_ignore_ascii_case(asked))
                    {
                        Some(field) if field.visible_for_strategy_kind(kind) => describe(field),
                        Some(field) => json!({"name":field.name,"status":"inapplicable"}),
                        None => json!({"name":asked,"status":"unknown_field"}),
                    }
                })
                .collect::<Vec<_>>()
        );
        return Ok(result);
    }
    result["sections_coverage"] = json!(coverage);
    result["sections"] = json!(
        schema
            .editor_sections_for_strategy_kind(kind)
            .iter()
            .map(|section| {
                let names: Vec<_> = section
                    .fields
                    .iter()
                    .map(|field| field.name.as_str())
                    .collect();
                // Match the exact-field selector limit. The Station adapter binds each batch
                // to the resolved core and kind when it constructs the continuation.
                let batches: Vec<_> = names.chunks(64).collect();
                json!({"section":section.title,"fields":names.len(),"fields_read":batches})
            })
            .collect::<Vec<_>>()
    );

    // Keep the shortcut array stable. The editor index covers kinds without shortcuts too.
    let detector_fields: &[&str] = match kind {
        StrategyKind::CHART_WALL => &["WallSize", "WallSpread", "RedWall"],
        StrategyKind::WATCHER => &[
            "WatchAddress",
            "WatchDirection",
            "WatchSameDirection",
            "WatchMinVolume",
            "WatchMinPosition",
            "WatchPriceDeviation",
        ],
        _ => &[],
    };
    result["detector_fields"] = json!(
        schema
            .fields_for_strategy_kind(kind)
            .filter(|field| detector_fields.contains(&field.name.as_str()))
            .map(describe)
            .collect::<Vec<_>>()
    );
    let selected = |names: &[&str]| {
        names
            .iter()
            .filter(|name| {
                schema
                    .field(name)
                    .is_some_and(|field| field.visible_for_strategy_kind(kind))
            })
            .copied()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    result["common_fields"] = json!({
        "filter":selected(&["CoinsWhiteList","CoinsBlackList","IgnoreTime","IgnoreSession","SessionStratMin","SessionStratMax"]),
        "trigger":selected(&["TriggerKey","TriggerByKey","TriggerKeyBuy","TriggerKeysBL"]),
        "order":selected(&["AutoBuy","AutoSell","OrderSize","EmulatorMode","OrdersCount"]),
    });
    result["trigger_prerequisites"] = json!({"requires":"Autotrading or global EmulatorMode",
        "effective":null,"evidence":"MoonDoc; inspect core status, manual trading settings and scoped problems. A strategy EmulatorMode value does not establish the global prerequisite."});
    if kind == StrategyKind::MANUAL {
        result["manual_workflow"] = json!({"entry":"explicit_order","preview_tool":"action_preview",
            "action_kind":"order_place","strategy_selector":"strategy_id",
            "evidence":"Select the saved Manual strategy ID when preparing the explicit order. The preview evaluates that order's inputs and observed core state."});
        result["trigger_prerequisites"]["applies_to"] = json!("optional_trigger_key_activation");
    }
    if kind == StrategyKind::CHART_WALL {
        result["detector_runtime"] = json!({"callback":null,"trigger":null,
            "evidence":"Check native market_detects and independently attributable trigger evidence. A book update alone records neither."});
    }
    if kind == StrategyKind::WATCHER {
        result["detector_runtime"] = json!({"subscription":null,"address_capacity":null,
            "evidence":"Saved checked state schedules membership reconciliation at explicit Start. Subscription requires a matching native lifecycle observation."});
    }
    Ok(result)
}

#[cfg(all(test, feature = "moonproto-diagnostics"))]
mod tests;
