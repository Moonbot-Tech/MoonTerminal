//! The live kind picklist serves discovery and edit admission. The SDK editor layout
//! provides the index into exact-field reads for each kind.

use anyhow::{Context, Result, ensure};
use moon_strategy_ops::fields::{hidden_kind_name, strategy_kind_is_hidden};
use moonproto::{
    MoonStateSnapshot, StrategyFieldUiKind, StrategyKind, StrategySchema, StrategySchemaField,
    StrategySchemaKind,
};
use serde_json::{Value, json};

use super::value;

/// The kinds a client may know of. An internal kind is answered as one the core never defined.
fn kinds(schema: &StrategySchema) -> impl Iterator<Item = &StrategySchemaKind> {
    schema
        .kinds
        .iter()
        .filter(|kind| !strategy_kind_is_hidden(kind.ordinal()))
}

/// Whether a field is worth naming: one that only an internal kind uses gives that kind away.
pub(super) fn field_is_shown(field: &StrategySchemaField) -> bool {
    let mut used_by = field.visible_strategy_kinds().peekable();
    used_by.peek().is_none() || used_by.any(|kind| !strategy_kind_is_hidden(kind.ordinal()))
}

/// The kinds a field applies to, as ordinals.
pub(super) fn visible_kinds(field: &StrategySchemaField) -> Vec<u8> {
    field
        .visible_strategy_kinds()
        .map(StrategyKind::ordinal)
        .filter(|&kind| !strategy_kind_is_hidden(kind))
        .collect()
}

/// A field's fixed choices; `SignalType` lists the kinds, so an internal one is left out.
pub(super) fn static_choices(field: &StrategySchemaField) -> Vec<&str> {
    field
        .static_picklist
        .iter()
        .map(String::as_str)
        .filter(|choice| field.name != "SignalType" || !hidden_kind_name(choice))
        .collect()
}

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
    let name = kinds(schema)
        .find(|defined| defined.kind() == kind)
        .map(|defined| defined.name.as_str())
        .context("unknown strategy kind")?;
    let status = availability(schema, name, current);
    ensure!(
        status != "unavailable",
        "strategy kind {name} is unavailable on this core (live SignalType picklist excludes it). {}",
        unavailable_reason(kind)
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
    field: &StrategySchemaField,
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

/// What a kind the core does not offer depends on. The wire carries no reason, so this names the
/// kind's own condition and never claims which part of it this core fails.
fn unavailable_reason(kind: StrategyKind) -> &'static str {
    match kind {
        StrategyKind::MOON_STRIKE => {
            "MoonStrike is an individual permission granted by a Moonbot administrator."
        }
        StrategyKind::WATCHER => "Watcher works only on Hyperliquid.",
        StrategyKind::NEW_LISTING => {
            "NewListing depends on the consent to send trade results. Check that it is given in the core's login settings on all of the user's cores; it has to stay on for at least a week before the type appears."
        }
        StrategyKind::MOON_HOOK => {
            "Automatic MoonHook comes with MoonBonus: the exchange account has to be registered through a Moonbot referral link."
        }
        StrategyKind::LIQUIDATIONS => {
            "Liquidations works only on futures with a supported liquidation feed."
        }
        _ => "The core does not offer this type and does not report why.",
    }
}

fn kind_status(kind: &StrategySchemaKind, status: &str) -> Value {
    let mut row = json!({"id":kind.ordinal(),"name":kind.name,"availability":status});
    match status {
        "offered" => {}
        "unavailable" => row["reason"] = json!(unavailable_reason(kind.kind())),
        // Without a qualified picklist there is nothing to explain yet.
        _ => row["reason"] = json!("unknown"),
    }
    row
}

pub(super) fn kind_list(schema: &StrategySchema, view: &str, current: bool) -> Value {
    json!(
        kinds(schema)
            .filter_map(|kind| {
                let status = availability(schema, &kind.name, current);
                (view == "defined" || view == status).then(|| kind_status(kind, status))
            })
            .collect::<Vec<_>>()
    )
}

/// Only claim a count when the core has supplied a qualified picklist.
pub(super) fn add_unavailable_count(result: &mut Value, schema: &StrategySchema, current: bool) {
    if let Some(choices) = current.then(|| offered(schema)).flatten() {
        let count = kinds(schema)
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
    dynamic_choices: impl Fn(&StrategySchemaField) -> Value,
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
        (Some(id), None) => kinds(schema).find(|kind| kind.ordinal() == id),
        (None, Some(name)) => kinds(schema).find(|kind| kind.name.eq_ignore_ascii_case(name)),
        _ => {
            anyhow::bail!("view=kind requires exactly one of strategy_kind and strategy_kind_name")
        }
    }
    .context("strategy kind not defined in this core schema")?;
    let kind = definition.kind();
    let status = availability(schema, &definition.name, current);
    let mut result = json!({"format_version":schema.format_version,"kind":kind_status(definition, status),
        "offer_coverage":offer_coverage(schema, current)});
    let coverage = if current {
        "current_schema"
    } else {
        "retained_schema_unverified"
    };
    let describe = |field: &StrategySchemaField| {
        json!({"name":field.name,
        "type":field.type_id.name(),"schema_default_candidate":field.default_value.as_ref().map(value),
        "static_choices":static_choices(field),"choice_coverage":coverage,
        "dynamic_choices":dynamic_choices(field)})
    };
    if !names.is_empty() {
        result["fields"] = json!(
            names
                .iter()
                .map(|asked| {
                    match schema.fields.iter().find(|field| {
                        field.name.eq_ignore_ascii_case(asked) && field_is_shown(field)
                    }) {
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
    if kind == StrategyKind::WATCHER {
        result["detector_runtime"] = json!({"subscription":null,"address_capacity":null,
            "evidence":"Saved checked state schedules membership reconciliation at explicit Start. Subscription requires a matching native lifecycle observation."});
    }
    Ok(result)
}

#[cfg(all(test, feature = "moonproto-diagnostics"))]
mod tests;
