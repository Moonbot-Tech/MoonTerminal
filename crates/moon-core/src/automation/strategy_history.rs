//! `strategy_versions`: a strategy's saved history from the archive, read-only.
//!
//! The archive is the one the Station keeps in step with every terminal, so its versions start
//! when a terminal or the Station first saw the strategy; `history_since` says when that was.

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Arguments of `strategy_versions`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Args {
    pub core: String,
    pub strategy_id: String,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    /// Instead of the list: the latest observation at or before this instant; inspect valid_to for coverage.
    pub at_ms: Option<i64>,
    /// With `at_ms`: only these fields, matched ignoring case.
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub offset: usize,
}

/// Versions one page holds.
const PAGE: usize = 50;
/// A changed value longer than this is shown as its length; coin lists run to kilobytes.
const LONG_VALUE: usize = 160;

/// Run `strategy_versions`.
///
/// Errors:
///     A bad id, an unreadable archive.
pub fn run(args: Args) -> Result<Value> {
    read_versions(args).map(archive_observation)
}

/// Archive times record Station observations, not proof of the settings applied to a fill.
fn archive_observation(mut answer: Value) -> Value {
    answer["time_basis"] = json!("archive_observation");
    answer["time_semantics"] = json!(
        "valid_from_ms, valid_to_ms and history_since_ms bound archived observations; they do not prove effective settings at trade/fill time, immutable configuration attribution, or clock alignment. With at_ms, values are the latest archived observation at or before the requested instant; inspect valid_to_ms because its interval may already have ended."
    );
    answer
}

/// Query the existing archive without changing its observation or paging algorithms.
fn read_versions(args: Args) -> Result<Value> {
    let core: u64 = args.core.parse().context("core must be a decimal id")?;
    let sid = args
        .strategy_id
        .parse::<u64>()
        .context("strategy_id must be a decimal id")? as i64;
    let Some(conn) = crate::strat_db::open_reader() else {
        return Ok(
            json!({"versions":[],"history_since_ms":null,"note":"no strategy archive on this Station yet"}),
        );
    };
    let since: Option<i64> = conn
        .query_row(
            "SELECT MIN(valid_from) FROM strategy_versions WHERE core_uid=?1 AND strategy_id=?2",
            rusqlite::params![core as i64, sid],
            |r| r.get(0),
        )
        .context("strategy archive unreadable")?;
    if let Some(at) = args.at_ms {
        return at_instant(&conn, core, sid, at, &args.fields, since);
    }
    let from = args.from_ms.unwrap_or(0);
    let to = args.to_ms.unwrap_or(i64::MAX);
    ensure!(to > from, "to_ms must be after from_ms");
    let mut stmt = conn.prepare(
        "SELECT valid_from, valid_to, change_kind, origin, n_changed, changed_json
         FROM strategy_versions WHERE core_uid=?1 AND strategy_id=?2 AND valid_from>=?3 AND valid_from<?4
         ORDER BY valid_from DESC LIMIT ?5 OFFSET ?6",
    )?;
    let rows = stmt.query_map(
        rusqlite::params![
            core as i64,
            sid,
            from,
            to,
            (PAGE + 1) as i64,
            args.offset as i64
        ],
        |r| {
            Ok(json!({
                "valid_from_ms": r.get::<_, i64>(0)?,
                "valid_to_ms": r.get::<_, Option<i64>>(1)?,
                "change_kind": r.get::<_, String>(2)?,
                "origin": r.get::<_, Option<String>>(3)?,
                "n_changed": r.get::<_, i64>(4)?,
                "changed": changed(r.get::<_, Option<String>>(5)?.as_deref()),
            }))
        },
    )?;
    let mut versions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let has_more = versions.len() > PAGE;
    versions.truncate(PAGE);
    let next = args.offset.saturating_add(versions.len());
    let mut answer = json!({
        "core": args.core, "strategy_id": args.strategy_id,
        "history_since_ms": since,
        "versions": versions, "has_more": has_more, "next_offset": next,
        "values_are_data": true,
    });
    if has_more {
        let mut arguments = json!({"core":args.core,"strategy_id":args.strategy_id,"offset":next});
        if let Some(from) = args.from_ms {
            arguments["from_ms"] = json!(from);
        }
        if let Some(to) = args.to_ms {
            arguments["to_ms"] = json!(to);
        }
        answer["next_page"] = json!({"tool":"strategy_versions","arguments":arguments});
    }
    Ok(answer)
}

/// Strategy fields that hold a coin list.
///
/// The strategy schema the core streams carries a type and a widget kind per field but no list
/// marker, so the names are kept here, once, for every reader that sizes or diffs a strategy
/// value: `strategy_versions` below, and the Station's `action_preview` and `strategy_compare`.
const COIN_LIST_FIELDS: [&str; 2] = [
    crate::feed::FIELD_COINS_BLACK_LIST,
    crate::feed::FIELD_COINS_WHITE_LIST,
];

/// The items of one strategy field's value, trimmed, non-empty and as written.
///
/// A coin list ([`COIN_LIST_FIELDS`], matched ignoring case) is split with
/// [`crate::symbol::split_coin_list`], the terminal's strategy separator set: a strategy list
/// takes spaces, commas or a comma and a space, so "ANC GALA" is two coins (#1448). Every other
/// field is split on commas only, as these readers always did: a free-text field such as
/// `Comment` is no list, and cutting it into words would show a reworded comment as no change.
///
/// Args:
///     field: The strategy field's name as the core spells it.
///     value: Its value.
///
/// Returns:
///     The items in field order; duplicates are kept.
pub fn field_items<'a>(field: &str, value: &'a str) -> Vec<&'a str> {
    if COIN_LIST_FIELDS
        .iter()
        .any(|list| list.eq_ignore_ascii_case(field))
    {
        crate::symbol::split_coin_list(value).collect()
    } else {
        value
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .collect()
    }
}

/// Keep large settings such as coin lists within the MCP response budget.
fn history_text(name: &str, text: &str) -> Value {
    let count = text.chars().count();
    if count > LONG_VALUE {
        json!({"long_text_chars":count, "items":field_items(name, text).len()})
    } else {
        json!(text)
    }
}

/// A version's diff with long values shown as their length and their item count.
///
/// Items are counted by [`field_items`]: a coin list coin by coin, any other field by commas.
fn changed(raw: Option<&str>) -> Value {
    let Some(Ok(Value::Object(map))) = raw.map(serde_json::from_str::<Value>) else {
        return Value::Null;
    };
    let short = |name: &str, v: &Value| match v {
        Value::String(text) => history_text(name, text),
        other => other.clone(),
    };
    map.into_iter()
        .map(|(name, pair)| {
            let old = pair
                .get("old")
                .map(|v| short(&name, v))
                .unwrap_or(Value::Null);
            let new = pair
                .get("new")
                .map(|v| short(&name, v))
                .unwrap_or(Value::Null);
            (name, json!({"old": old, "new": new}))
        })
        .collect::<Map<_, _>>()
        .into()
}

/// The latest observation at or before `at`; its interval may have ended. Narrow values to `fields`.
fn at_instant(
    conn: &rusqlite::Connection,
    core: u64,
    sid: i64,
    at: i64,
    fields: &[String],
    since: Option<i64>,
) -> Result<Value> {
    let found: Option<(i64, Option<i64>, String)> = conn
        .query_row(
            "SELECT valid_from, valid_to, raw_json FROM strategy_versions
             WHERE core_uid=?1 AND strategy_id=?2 AND valid_from<=?3 ORDER BY valid_from DESC LIMIT 1",
            rusqlite::params![core as i64, sid, at],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((from, to, raw)) = found else {
        return Ok(
            json!({"at_ms": at, "version": null, "history_since_ms": since,
            "meaning": if since.is_some() { "the instant predates the archived history" } else { "no version of this strategy was ever archived" }}),
        );
    };
    let Value::Object(mut all) =
        serde_json::from_str::<Value>(&raw).context("archived version unreadable")?
    else {
        anyhow::bail!("archived version is not an object");
    };
    let marker = all.remove(crate::strat_db::SAVED_FIELDS_KEY);
    let saved = marker.as_ref().and_then(|origin| {
        origin
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<std::collections::HashSet<_>>>()
    });
    let values: Map<String, Value> = all
        .into_iter()
        .filter(|(name, _)| !name.starts_with("__"))
        .filter(|(name, _)| {
            fields.is_empty() || fields.iter().any(|f| f.eq_ignore_ascii_case(name))
        })
        .collect();
    let absent: Vec<&String> = fields
        .iter()
        .filter(|f| !values.keys().any(|k| k.eq_ignore_ascii_case(f)))
        .collect();
    let status: Map<String, Value> = values
        .keys()
        .map(|name| {
            let value_origin = match &saved {
                Some(saved) if !values[name].is_null() => {
                    if saved.contains(name.as_str()) {
                        "saved_core_snapshot"
                    } else {
                        "schema_default_candidate"
                    }
                }
                _ => "unknown",
            };
            (name.clone(), json!(value_origin))
        })
        .chain(
            absent
                .iter()
                .map(|name| (name.to_string(), json!("unknown"))),
        )
        .collect();
    let mut answer = json!({"at_ms": at, "valid_from_ms": from, "valid_to_ms": to, "history_since_ms":since,
        "fields": values, "field_value_origins":status, "values_are_data": true,
        "field_value_origins_meaning":"Origin at the archived observation: saved_core_snapshot for an explicit snapshot field, schema_default_candidate for an omitted field populated from the observed kind schema, and unknown when evidence is unavailable. Legacy normalized values are preserved with unknown origin. Neither origin proves the configuration of a worker or fill."});
    if !absent.is_empty() {
        answer["absent_fields"] = json!(absent);
    }
    Ok(answer)
}

/// A UTC interval and an optional trade entry inside it.
#[derive(Deserialize, serde::Serialize)]
pub struct CoreInterval {
    pub core: String,
    pub strategy_id: String,
    pub from_ms: i64,
    pub to_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fields: Vec<String>,
    #[serde(default)]
    offset: usize,
}

/// Return the nearest saved edit per field with its source time; a core can reuse an ID.
pub fn core_edits(args: &CoreInterval, history: &moonproto::StrategyHistory) -> Value {
    let since = history.since.unix_millis();
    let mut values = BTreeMap::new();
    let mut changes = Vec::new();
    let mut total = 0usize;
    for edit in &history.edits {
        let time = edit.at.unix_millis();
        for change in &edit.changes {
            if !args.fields.is_empty()
                && !args
                    .fields
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(&change.field))
            {
                continue;
            }
            if let Some(at) = args.at_ms.filter(|at| *at >= since) {
                let (relation, value) = if time <= at {
                    ("at_or_before", &change.new)
                } else {
                    ("after", &change.old)
                };
                let replace = values
                    .get(&change.field)
                    .is_none_or(|&(old_time, old_id, _, _)| {
                        if time <= at {
                            old_time > at || (time, edit.id) > (old_time, old_id)
                        } else {
                            old_time > at && (time, edit.id) < (old_time, old_id)
                        }
                    });
                if replace {
                    values.insert(&change.field, (time, edit.id, relation, value));
                }
            }
            if total >= args.offset && changes.len() < 50 {
                changes.push(json!({"edit_id":edit.id.to_string(),"at_ms":time,"client_id":edit.client_id.to_string(),
                    "field":change.field,"old":history_text(&change.field, &change.old),"new":history_text(&change.field, &change.new)}));
            }
            total += 1;
        }
    }
    let next = args.offset.saturating_add(changes.len());
    let unknown: Vec<_> = args
        .fields
        .iter()
        .filter(|name| !values.keys().any(|field| field.eq_ignore_ascii_case(name)))
        .collect();
    let omitted = values.len().saturating_sub(64);
    let evidence: Map<_, _> = values
        .into_iter().take(64)
        .map(|(field, (time, id, relation, value))| {
            (
                field.clone(),
                json!({"edit_id":id.to_string(),"edit_ms":time,"relation":relation,"value":history_text(field, value)}),
            )
        })
        .collect();
    let mut answer = json!({"core":args.core,"strategy_id":args.strategy_id,"source":"core_saved_edits","history_since_ms":since,
        "from_ms":args.from_ms,"to_ms":args.to_ms,"partial_coverage":args.from_ms < since,"changes":changes,"has_more":next < total,
        "next_offset":next,
        "meaning":"These edits belong to a strategy ID. The core can reuse IDs after deletion and does not journal strategy lifetimes or manual position overrides. An edit tied to a trade timestamp cannot establish their relative order. Values between edits are not confirmed. Select exact fields to inspect further evidence."});
    if let Some(at) = args.at_ms {
        answer["at_ms"] = json!(at);
        answer["field_edit_evidence"] = json!(evidence);
        answer["field_edit_evidence_omitted"] = json!(omitted);
        answer["unknown_fields"] = json!(unknown);
    }
    if next < total {
        let mut arguments = json!(args);
        arguments["offset"] = json!(next);
        answer["next_page"] = json!({"tool":"strategy_edit_history","arguments":arguments});
    }
    answer
}

#[cfg(test)]
mod tests;
