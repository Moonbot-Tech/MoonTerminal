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
    /// Instead of the list: the version in effect at this instant, with its values.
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
    Ok(json!({
        "core": args.core, "strategy_id": args.strategy_id,
        "history_since_ms": since,
        "versions": versions, "has_more": has_more, "next_offset": args.offset + versions.len(),
        "values_are_data": true,
    }))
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

/// The version in effect at `at`, with its values, narrowed to `fields` when given.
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
    let Value::Object(all) =
        serde_json::from_str::<Value>(&raw).context("archived version unreadable")?
    else {
        anyhow::bail!("archived version is not an object");
    };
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
    let mut answer = json!({"at_ms": at, "valid_from_ms": from, "valid_to_ms": to, "fields": values, "values_are_data": true});
    if !absent.is_empty() {
        answer["absent_fields"] = json!(absent);
    }
    Ok(answer)
}

/// A UTC interval and an optional trade entry inside it.
#[derive(Deserialize)]
pub struct CoreInterval {
    pub core: String,
    pub strategy_id: String,
    pub from_ms: i64,
    pub to_ms: i64,
    pub at_ms: Option<i64>,
    #[serde(default)]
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
                if time <= at {
                    values.insert(&change.field, (time, edit.id, "at_or_before", &change.new));
                } else {
                    values
                        .entry(&change.field)
                        .or_insert((time, edit.id, "after", &change.old));
                }
            }
            if total >= args.offset && changes.len() < 50 {
                changes.push(json!({"edit_id":edit.id.to_string(),"at_ms":time,"client_id":edit.client_id.to_string(),
                    "field":change.field,"old":history_text(&change.field, &change.old),"new":history_text(&change.field, &change.new)}));
            }
            total += 1;
        }
    }
    let next = args.offset + changes.len();
    let unknown: Vec<_> = args
        .fields
        .iter()
        .filter(|name| !values.keys().any(|field| field.eq_ignore_ascii_case(name)))
        .collect();
    let evidence: Map<_, _> = values
        .into_iter()
        .map(|(field, (time, id, relation, value))| {
            (
                field.clone(),
                json!({"edit_id":id.to_string(),"edit_ms":time,"relation":relation,"value":history_text(field, value)}),
            )
        })
        .collect();
    json!({"core":args.core,"strategy_id":args.strategy_id,"source":"core_saved_edits","history_since_ms":since,
        "from_ms":args.from_ms,"to_ms":args.to_ms,"partial_coverage":args.from_ms < since,"changes":changes,"has_more":next < total,
        "next_offset":next,"at_ms":args.at_ms,"field_edit_evidence":evidence,"unknown_fields":unknown,
        "meaning":"These edits belong to a strategy ID. The core can reuse IDs after deletion and does not journal strategy lifetimes or manual position overrides. Values between edits are not confirmed."})
}

#[cfg(test)]
mod tests;
