//! Compare explicit requests with physical snapshots without filling omitted fields.

use std::collections::BTreeSet;

use moonproto::{MoonClient, MoonStateSnapshot};
use serde_json::{Value, json};

use super::{Action, runtime_current};

pub(in crate::automation) fn start(
    client: &MoonClient,
    snapshot: &MoonStateSnapshot,
    observed: Option<&super::super::ConnectionOrigin>,
    saved: Option<&super::super::ConnectionOrigin>,
) -> Value {
    let checked = saved
        .filter(|origin| origin.matches(client, snapshot))
        .map(|_| {
            snapshot
                .strategy_snapshots()
                .filter(|strategy| strategy.checked)
                .map(|strategy| strategy.strategy_id)
                .collect()
        });
    let pending = snapshot
        .strats()
        .strategy_edits()
        .map(|(id, _)| id)
        .collect();
    let current = runtime_current(client, snapshot, observed);
    let members = snapshot.strats().active_strategy_ids();
    membership(
        checked,
        pending,
        members.as_deref(),
        snapshot.strats().strategies_running(),
        current,
    )
}

fn membership(
    checked: Option<BTreeSet<u64>>,
    pending: BTreeSet<u64>,
    members: Option<&[u64]>,
    engine: Option<bool>,
    current: bool,
) -> Value {
    let (active, source) = match (current, members, engine) {
        (true, Some(members), _) => (
            Some(members.iter().copied().collect::<BTreeSet<_>>()),
            "active_strategy_ids",
        ),
        (true, None, Some(false)) => (Some(BTreeSet::new()), "global_engine_stopped"),
        (true, None, _) => (None, "membership_unavailable"),
        (false, _, _) => (None, "awaiting_current_runtime"),
    };
    fn ids<'a>(ids: impl IntoIterator<Item = &'a u64>) -> Vec<String> {
        ids.into_iter().map(u64::to_string).collect()
    }
    let comparable = active.as_ref().zip(checked.as_ref());
    let enter = comparable.map(|(active, checked)| ids(checked.difference(active)));
    let leave = comparable.map(|(active, checked)| ids(active.difference(checked)));
    json!({"checked_ids":checked.as_ref().map(ids),"active_ids":active.as_ref().map(ids),
        "checked_source":if checked.is_some() { "current_full_snapshot_observed" } else { "saved_snapshot_unverified" },
        "expected_enter_ids":enter,"expected_leave_ids":leave,"active_source":source,
        "pending_edit_ids":ids(&pending),"orders":null,"worker_effects":null,
        "coverage":"Expected reconciliation uses the current saved checkboxes. Pending edits, producer enforcement and order or worker effects require later observation."})
}

/// The exact fields the typed editor requested, extracted before discarding full preview rows.
/// `fields` contains only normalized explicit requests; `attrs` contains explicit attributes.
pub fn requested(action: &Action, preview: &Value) -> Value {
    let mut by_id = serde_json::Map::new();
    match action {
        Action::StrategyEdit { edits, .. } => {
            for (edit, row) in edits
                .iter()
                .zip(preview["strategies"].as_array().into_iter().flatten())
            {
                if row["unchanged"] == true {
                    continue;
                }
                let mut attrs = serde_json::Map::new();
                if edit.checked.is_some() {
                    attrs.insert("checked".into(), row["after"]["checked"].clone());
                }
                if edit.path.is_some() {
                    attrs.insert("path".into(), row["after"]["path"].clone());
                }
                if edit.fields.contains_key("SignalType") {
                    attrs.insert("kind".into(), row["after"]["kind"].clone());
                }
                by_id.insert(
                    edit.id.to_string(),
                    request_row(&row["after"], edit.fields.keys().map(String::as_str), attrs),
                );
            }
        }
        Action::StrategyCreate { fields, .. } => {
            if let Some(id) = preview["id"].as_str() {
                let after = &preview["after"];
                let attrs = ["kind", "checked", "path"]
                    .into_iter()
                    .map(|key| (key.to_owned(), after[key].clone()))
                    .collect();
                by_id.insert(
                    id.to_owned(),
                    request_row(
                        after,
                        fields
                            .keys()
                            .map(String::as_str)
                            .chain(["StrategyName", "SignalType"]),
                        attrs,
                    ),
                );
            }
        }
        _ => {}
    }
    Value::Object(by_id)
}

fn request_row<'a>(
    after: &Value,
    names: impl Iterator<Item = &'a str>,
    attrs: serde_json::Map<String, Value>,
) -> Value {
    let fields: serde_json::Map<_, _> = names
        .filter_map(|name| Some((name.to_owned(), after["fields"].get(name)?.clone())))
        .collect();
    json!({"fields":fields,"attributes":attrs})
}

pub fn field_names(request: &Value) -> Vec<&str> {
    request["fields"]
        .as_object()
        .into_iter()
        .flat_map(|fields| fields.keys().map(String::as_str))
        .collect()
}

/// A bounded sample of explicitly requested values physically present in the saved row.
pub(in crate::automation) fn observed_values(
    requested: &Value,
    actual: &moonproto::StrategySnapshot,
) -> Value {
    const LIMIT: usize = 8;
    let mut values = serde_json::Map::new();
    let mut omitted = 0;
    for (name, field) in field_names(requested)
        .into_iter()
        .filter_map(|name| Some((name, actual.fields.get(name)?)))
    {
        if values.len() >= LIMIT {
            omitted += 1;
            continue;
        }
        let value = super::value(field);
        if let Some(text) = value
            .as_str()
            .filter(|text| text.chars().nth(120).is_some())
        {
            values.insert(
                name.to_owned(),
                json!({"prefix":super::super::clip(text),"truncated":true}),
            );
        } else {
            values.insert(name.to_owned(), value);
        }
    }
    json!({"values":values,"details_omitted":omitted})
}

pub(in crate::automation) fn compare(
    requested: &Value,
    actual: &moonproto::StrategySnapshot,
    schema: Option<&moonproto::StrategySchema>,
) -> Value {
    let mut same = Vec::new();
    let mut different = Vec::new();
    let mut omitted = Vec::new();
    let mut inapplicable = Vec::new();
    for (name, wanted) in requested["fields"].as_object().into_iter().flatten() {
        match actual.fields.get(name) {
            Some(field) if super::value(field) == *wanted => same.push(name),
            Some(_) => different.push(name),
            None if schema
                .and_then(|schema| schema.field(name))
                .is_some_and(|field| !field.visible_for_strategy_kind(actual.kind())) =>
            {
                inapplicable.push(name)
            }
            None => omitted.push(name),
        }
    }
    let mut attribute_status = serde_json::Map::new();
    for (name, wanted) in requested["attributes"].as_object().into_iter().flatten() {
        let saved = match name.as_str() {
            "checked" => json!(actual.checked),
            "path" => json!(actual.path),
            "kind" => json!(actual.kind().ordinal()),
            _ => Value::Null,
        };
        attribute_status.insert(
            name.clone(),
            json!({"requested":wanted,"observed":saved,
            "status":if saved == *wanted { "equal" } else { "different" }}),
        );
    }
    let all_equal = different.is_empty()
        && omitted.is_empty()
        && inapplicable.is_empty()
        && attribute_status
            .values()
            .all(|status| status["status"] == "equal");
    let detail = |names: Vec<&String>| json!({"names":names.iter().take(16).collect::<Vec<_>>(),"count":names.len()});
    json!({"observed_revision":{"version":actual.strategy_ver,"last_date":actual.last_date.to_string()},
        "requested_state_observed":all_equal,"fields":{"observed_equal":detail(same),"observed_different":detail(different),
            "omitted_unverified":detail(omitted),"inapplicable":detail(inapplicable)},"attributes":attribute_status,
        "effective":null})
}

#[cfg(test)]
mod tests;
