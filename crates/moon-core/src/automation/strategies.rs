//! Exact strategy reads and schema-validated edits; formatting never participates in a write.

use anyhow::{Context, Result, bail, ensure};
use moon_strategy_ops::stamp::{EditTime, date_edit};
use moon_strategy_ops::view::StrategyView;
use moonproto::{
    FieldValue, MoonClient, StrategyEditor, StrategyFieldType, StrategyKind, StrategySchema,
    StrategySnapshot,
};
use serde_json::{Value, json};

use super::{Action, SentRevision, StrategyFieldEdit};

pub(super) mod evidence;
pub(super) mod schema_view;

/// Preserve every numeric bit; 64-bit integers use strings to survive JavaScript MCP clients.
fn value(field: &FieldValue) -> Value {
    match field {
        FieldValue::Bool(v) => json!(v),
        FieldValue::Int32(v) => json!(v),
        FieldValue::Int64(v) => json!(v.to_string()),
        FieldValue::Double(v) => json!(v),
        FieldValue::String(v) => json!(v),
        FieldValue::Byte(v) => json!(v),
        FieldValue::Word(v) => json!(v),
        FieldValue::UInt32(v) => json!(v),
        FieldValue::UInt64(v) => json!(v.to_string()),
        FieldValue::Single(v) => json!(v),
    }
}

/// An unrounded strategy with revision and identity distinct from its editable fields.
pub(super) fn row(strategy: &StrategySnapshot) -> Value {
    let fields: serde_json::Map<_, _> = strategy
        .fields
        .iter()
        .map(|(k, v)| (k.to_string(), value(v)))
        .collect();
    json!({"id":strategy.strategy_id.to_string(),"version":strategy.strategy_ver,"last_date":strategy.last_date,
        "kind":strategy.kind().ordinal(),"checked":strategy.checked,"path":strategy.path,"fields":fields})
}

/// Optional lexical discovery uses the same live schema, never a separate field catalogue.
pub(super) fn schema_selected(
    client: &MoonClient,
    kind: Option<u8>,
    name: Option<&str>,
    prefix: Option<&str>,
    offset: usize,
    schema_proof: Option<&super::ConnectionOrigin>,
) -> Result<Value> {
    ensure!(
        name.is_none() || prefix.is_none(),
        "field and field_prefix are mutually exclusive"
    );
    ensure!(
        prefix.is_none_or(|p| !p.is_empty()),
        "field_prefix must not be empty"
    );
    let snapshot = client.snapshot().context("no live snapshot")?;
    let schema = snapshot
        .strats()
        .strategy_schema()
        .context("strategy schema unavailable")?;
    let fields = schema
        .fields
        .iter()
        .filter(|f| schema_view::field_is_shown(f))
        .filter(|f| kind.is_none_or(|k| schema_view::visible_kinds(f).contains(&k)))
        .filter(|f| field_matches(&f.name, name, prefix));
    let mut answer = schema_page(fields, offset, |f| {
        json!({
            "name":f.name,"type":f.type_id.name(),"default":f.default_value.as_ref().map(value),
            "visible_kinds":schema_view::visible_kinds(f),
            "static_choices":schema_view::static_choices(f),"dynamic_choices":f.dynamic_picklist.as_ref().map(|p| p.values_from_snapshots(snapshot.strategy_snapshots())),
            "layout":format!("{:?}",f.layout)
        })
    });
    answer["format_version"] = json!(schema.format_version);
    answer["schema_revision"] = json!(snapshot.strats().strategy_schema_revision().to_string());
    let schema_current = schema_proof.is_some_and(|origin| origin.matches(client, &snapshot));
    answer["kinds"] = schema_view::kind_list(schema, "offered", schema_current);
    answer["offer_coverage"] = schema_view::offer_coverage(schema, schema_current);
    schema_view::add_unavailable_count(&mut answer, schema, schema_current);
    answer["kinds_scope"] = json!("offered from the live SignalType picklist");
    Ok(answer)
}

/// Case-insensitive exact/prefix names are lexical selectors, independent of field projection.
fn field_matches(field: &str, name: Option<&str>, prefix: Option<&str>) -> bool {
    name.is_none_or(|name| field.eq_ignore_ascii_case(name))
        && prefix.is_none_or(|prefix| {
            field
                .as_bytes()
                .get(..prefix.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(prefix.as_bytes()))
        })
}

/// Count matching references, then project only the returned page (dynamic choices can be costly).
fn schema_page<T>(
    fields: impl Iterator<Item = T>,
    offset: usize,
    project: impl Fn(T) -> Value,
) -> Value {
    let matched: Vec<_> = fields.collect();
    let matched_fields = matched.len();
    let fields: Vec<_> = matched
        .into_iter()
        .skip(offset)
        .take(50)
        .map(project)
        .collect();
    json!({"next_offset":offset.saturating_add(fields.len()),"returned_count":fields.len(),
        "matched_fields":matched_fields,"has_more":offset.saturating_add(fields.len())<matched_fields,
        "fields":fields,"semantics":"Schema supplies types and visibility, not effective runtime values. A null default is unknown. Use MoonDoc for units, dependencies and trading meaning. Int64/UInt64 values are decimal strings. field is case-insensitive exact; field_prefix is lexical only, not a complete detector group. Counts cover the filtered selection."})
}

/// Whether a strategy runs, and on what evidence: per-strategy membership, or a stopped engine
/// on a core that reports no membership.
fn activity(
    members: Option<&[u64]>,
    engine: Option<bool>,
    id: u64,
) -> (Option<bool>, &'static str) {
    use moon_strategy_ops::ops::delete::{ActivitySource, strategy_is_active};

    let (active, evidence) = strategy_is_active(members, engine, id);
    let source = match evidence {
        ActivitySource::Members => "active_strategy_ids",
        ActivitySource::EngineStopped => "global_engine_stopped",
        ActivitySource::Unknown => "membership_unavailable",
    };
    (active, source)
}

/// Whether the snapshot's runtime state may be reported as current: a runtime packet was seen on
/// the connection proof `snapshot` still belongs to, or the core reports no exchange code, so no
/// proof can ever exist and its retained state is read as before proofs did.
pub(super) fn runtime_current(
    client: &MoonClient,
    snapshot: &moonproto::MoonStateSnapshot,
    observed: Option<&super::ConnectionOrigin>,
) -> bool {
    snapshot.server_info().exchange_code.is_none()
        || observed.is_some_and(|origin| origin.matches(client, snapshot))
}

/// The current schema can qualify an omitted field's applicability and default candidate.
pub(super) fn qualified_schema<'a>(
    client: &MoonClient,
    snapshot: &'a moonproto::MoonStateSnapshot,
    proof: Option<&super::ConnectionOrigin>,
) -> Option<&'a StrategySchema> {
    snapshot
        .strats()
        .strategy_schema()
        .filter(|_| proof.is_some_and(|origin| origin.matches(client, snapshot)))
}

pub(super) fn missing_saved_strategy(current: bool) -> &'static str {
    if current {
        "strategy not found in the current snapshot; refresh strategy_list on the same core before selecting an id"
    } else {
        "strategy absent from the retained snapshot; current saved state is unknown"
    }
}

fn saved_coverage(
    client: &MoonClient,
    snapshot: &moonproto::MoonStateSnapshot,
    proof: Option<&super::ConnectionOrigin>,
) -> &'static str {
    if proof.is_some_and(|origin| origin.matches(client, snapshot)) {
        "current_full_snapshot_observed"
    } else {
        "retained_unverified"
    }
}

/// What vouches for the run state a read reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RuntimeEvidence {
    /// Nothing: the retained state may describe a connection or process that is gone.
    Unverified,
    /// The process now answering reported it, but no packet has repeated it since the link came
    /// back. Only a host that keeps its client across a lost link (the terminal) reads this: the
    /// SDK clears the state on the first packet of a new session or process, and a restarted
    /// core's connection proof needs two of its answers first, so what is still held then is this
    /// process's last report. A change lost with the link would not show.
    Retained,
    /// A runtime packet was seen on this very connection, or the core can never prove one.
    Current,
}

/// The evidence behind `snapshot`'s run state.
///
/// Args:
///     observed: The proof a runtime packet was accepted under.
///     kept: The connection proof, on a host that keeps its client across a lost link.
pub(super) fn runtime_evidence(
    client: &MoonClient,
    snapshot: &moonproto::MoonStateSnapshot,
    observed: Option<&super::ConnectionOrigin>,
    kept: Option<&super::ConnectionOrigin>,
) -> RuntimeEvidence {
    if runtime_current(client, snapshot, observed) {
        RuntimeEvidence::Current
    } else if kept.is_some_and(|origin| origin.matches(client, snapshot)) {
        RuntimeEvidence::Retained
    } else {
        RuntimeEvidence::Unverified
    }
}

/// Attach the independently observed runtime state to a saved strategy row.
pub(super) fn annotate_runtime(
    row: &mut Value,
    members: Option<&[u64]>,
    engine: Option<bool>,
    id: u64,
    pending_edit: bool,
    evidence: RuntimeEvidence,
) {
    let (active, source) = match evidence {
        RuntimeEvidence::Unverified => (None, "awaiting_current_runtime"),
        RuntimeEvidence::Current => activity(members, engine, id),
        RuntimeEvidence::Retained => match activity(members, engine, id) {
            (Some(active), _) => (Some(active), "last_report_before_link_resume"),
            unknown => unknown,
        },
    };
    row["active"] = json!(active);
    row["active_source"] = json!(source);
    row["pending_edit"] = json!(pending_edit);
}

pub(super) fn annotate_lifecycle(row: &mut Value, kind: StrategyKind) {
    if kind == StrategyKind::WATCHER {
        row["watcher_lifecycle"] = json!({"subscription":null,"ack":null,
            "ack_status":"unknown","source":"no scoped Watcher subscription ACK in the SDK strategy state",
            "reconciliation":"explicit_trading_start",
            "reconcile":"Trading Start reconciles the saved Watcher checkbox with the live subscription. Observe subscription or release independently."});
    }
}

/// Read retained core state; unresolved local desired values are not passed off as applied values.
pub(super) fn read(
    client: &MoonClient,
    id: Option<u64>,
    offset: usize,
    proof: super::StrategyProofs<'_>,
    kept: Option<&super::ConnectionOrigin>,
) -> Result<Value> {
    let snapshot = client.snapshot().context("no live snapshot")?;
    let schema = snapshot.strats().strategy_schema();
    let evidence = runtime_evidence(client, &snapshot, proof.runtime, kept);
    let members = snapshot.strats().active_strategy_ids();
    let engine = snapshot.strats().strategies_running();
    let saved_current = proof
        .saved
        .is_some_and(|origin| origin.matches(client, &snapshot));
    let mut result = strategy_page(
        snapshot
            .strategy_snapshots()
            .filter(|s| id.is_none_or(|id| s.strategy_id == id)),
        id.is_some(),
        offset,
        saved_current,
        |s| {
            let mut result = if id.is_some() {
                row(s)
            } else {
                let mut item = json!({"id":s.strategy_id.to_string(),"name":s.fields.get("StrategyName").map(value),"kind":s.kind().ordinal(),"checked":s.checked,"path":s.path});
                if let Some(name) =
                    schema.and_then(|schema| schema.kind_name_for_strategy_kind(s.kind()))
                {
                    item["kind_name"] = json!(name);
                }
                item
            };
            annotate_runtime(
                &mut result,
                members.as_deref(),
                engine,
                s.strategy_id,
                snapshot.strategy_edit(s.strategy_id).is_some(),
                evidence,
            );
            annotate_lifecycle(&mut result, s.kind());
            result
        },
    )?;
    result["saved_coverage"] = json!(saved_coverage(client, &snapshot, proof.saved));
    Ok(result)
}

/// Look ahead once for lists, including full 50-row final pages. Retain the legacy numeric offset.
fn strategy_page<T>(
    rows: impl Iterator<Item = T>,
    single: bool,
    offset: usize,
    saved_current: bool,
    project: impl FnMut(T) -> Value,
) -> Result<Value> {
    let mut rows = rows.skip(offset);
    let strategies: Vec<_> = rows
        .by_ref()
        .take(if single { 1 } else { 50 })
        .map(project)
        .collect();
    ensure!(
        !single || !strategies.is_empty(),
        missing_saved_strategy(saved_current)
    );
    let mut answer = json!({"source":"ActiveLib core snapshot","next_offset":offset.saturating_add(strategies.len()),"strategies":strategies});
    if !single {
        answer["has_more"] = json!(rows.next().is_some());
    }
    Ok(answer)
}

/// Read selected saved values and schema origins from one snapshot; unavailable schema is unknown.
pub(super) fn read_selected(
    client: &MoonClient,
    id: u64,
    names: &[String],
    proof: super::StrategyProofs<'_>,
    kept: Option<&super::ConnectionOrigin>,
) -> Result<Value> {
    let snapshot = client.snapshot().context("no live snapshot")?;
    let saved_current = proof
        .saved
        .is_some_and(|origin| origin.matches(client, &snapshot));
    let strategy = snapshot
        .strategy_snapshots()
        .find(|s| s.strategy_id == id)
        .with_context(|| missing_saved_strategy(saved_current))?;
    let schema = qualified_schema(client, &snapshot, proof.schema);
    let mut result = row(strategy);
    let evidence = runtime_evidence(client, &snapshot, proof.runtime, kept);
    annotate_runtime(
        &mut result,
        snapshot.strats().active_strategy_ids().as_deref(),
        snapshot.strats().strategies_running(),
        id,
        snapshot.strategy_edit(id).is_some(),
        evidence,
    );
    annotate_lifecycle(&mut result, strategy.kind());
    select_fields(&mut result, names, |name| {
        schema.map(|schema| {
            schema
                .fields
                .iter()
                .find(|f| f.name.eq_ignore_ascii_case(name))
                .map(|f| {
                    (
                        f.visible_for_strategy_kind(strategy.kind()),
                        f.default_value.as_ref().map(value),
                    )
                })
        })
    });
    Ok(
        json!({"source":"ActiveLib core snapshot","saved_coverage":saved_coverage(client, &snapshot, proof.saved),
        "schema_coverage":if schema.is_some() { "current" } else { "unverified" },
        "next_offset":1,"strategies":[result],
        "identity_semantics":{"version":"strategy format version, not a content revision",
        "last_date":"core strategy revision stamp, not an immutable content hash or fill acknowledgement"}}),
    )
}

/// Preserve raw absence while separating saved values, schema candidates and unknowns.
/// `lookup`: None means no schema; Some(None) means the field is unknown to this schema.
fn select_fields(
    strategy: &mut Value,
    names: &[String],
    lookup: impl Fn(&str) -> Option<Option<(bool, Option<Value>)>>,
) {
    let Some(fields) = strategy.get_mut("fields").and_then(Value::as_object_mut) else {
        return;
    };
    fields.retain(|name, _| names.iter().any(|asked| asked.eq_ignore_ascii_case(name)));
    let mut status = serde_json::Map::new();
    let absent: Vec<_> = names
        .iter()
        .filter(|name| !fields.keys().any(|field| field.eq_ignore_ascii_case(name)))
        .collect();
    for name in names {
        let saved_name = fields.keys().find(|field| field.eq_ignore_ascii_case(name));
        let key = saved_name.unwrap_or(name);
        if status
            .keys()
            .any(|previous: &String| previous.eq_ignore_ascii_case(key))
        {
            continue;
        }
        let schema = lookup(key);
        let applicable = schema
            .as_ref()
            .and_then(|field| field.as_ref().map(|(visible, _)| *visible));
        let mut state = json!({"applicable":applicable,"effective":null});
        if saved_name.is_some() {
            state["value_origin"] = json!("saved_core_snapshot");
            if applicable == Some(false) {
                state["schema_discrepancy"] =
                    json!("saved field is not visible for this kind in the current schema");
            }
        } else {
            match schema {
                Some(Some((false, _))) => {
                    state["value_origin"] = json!("not_applicable");
                }
                Some(Some((true, Some(default)))) if !default.is_null() => {
                    state["value_origin"] = json!("schema_default_candidate");
                    state["schema_default"] = default;
                }
                other => {
                    state["value_origin"] = json!("unknown");
                    state["unknown_reason"] = json!(match other {
                        None => "schema_unavailable",
                        Some(None) => "field_not_in_schema",
                        Some(Some((true, Some(_)))) => "default_not_representable",
                        _ => "default_not_supplied",
                    });
                }
            }
        }
        status.insert(key.clone(), state);
    }
    if !absent.is_empty() {
        strategy["absent_fields"] = json!(absent);
        strategy["absent_fields_mean"] = json!(
            "Not sent by the core. Consult field_status; missing or null schema defaults remain unknown."
        );
    }
    strategy["field_status"] = status.into();
    strategy["field_status_meaning"] = json!(
        "Saved snapshot values and schema-default candidates are not proof of effective runtime state. Pending local desired values are excluded. Documentation defaults do not resolve missing live defaults."
    );
}

/// Preview and recheck a delete against the confirmed row, never a timed-out desired value.
pub(crate) fn delete_row(view: StrategyView<'_>, id: u64) -> Result<&StrategySnapshot> {
    moon_strategy_ops::ops::delete::require_deletable(view, id)?;
    ensure!(
        view.edit_status(id) != Some(moonproto::StrategyEditStatus::Pending),
        "a strategy edit is awaiting core confirmation"
    );
    view.snapshot(id).context("strategy not found")
}

/// Validate the saved base and reject edits competing with the requested action.
pub(super) fn preview(
    client: &MoonClient,
    action: &Action,
    proof: super::StrategyProofs<'_>,
) -> Result<Value> {
    let snapshot = client.snapshot().context("no live snapshot")?;
    super::require_strategy_edit_base(
        action,
        proof
            .saved
            .is_some_and(|origin| origin.matches(client, &snapshot)),
    )?;
    let schema = snapshot
        .strats()
        .strategy_schema()
        .context("strategy schema unavailable")?;
    match action {
        // One pending strategy fails the whole batch: sending the rest would leave the client
        // holding a list it believes was applied together.
        Action::StrategyEdit { edits, .. } => {
            for edit in edits {
                ensure!(
                    snapshot.strategy_edit(edit.id).is_none(),
                    "strategy {} already has a pending edit; observe its result first, nothing \
                     was sent",
                    edit.id
                );
            }
        }
        Action::StrategyDelete { id } => {
            delete_row(StrategyView::from_strats(snapshot.strats()), *id)?;
        }
        Action::StrategyCreate { .. } => ensure!(
            snapshot.strats().strategy_edits().next().is_none(),
            "wait for pending strategy edits before creating a strategy"
        ),
        _ => {}
    }
    let mut full = snapshot.strategy_snapshot_vec();
    transform(
        &mut full,
        schema,
        action,
        None,
        proof
            .schema
            .is_some_and(|origin| origin.matches(client, &snapshot)),
    )
}

/// Recheck the complete preview against the effective set or the single confirmed delete target.
///
/// Returns:
///     The rebuilt preview and the revisions it puts on the wire: every strategy an edit
///     changes, the strategy a create makes, nothing for a delete.
pub(crate) fn apply(
    full: &mut Vec<StrategySnapshot>,
    schema: Option<&StrategySchema>,
    action: &Action,
    expected: &Value,
    at: &EditTime,
    schema_current: bool,
) -> Result<(Value, Vec<SentRevision>)> {
    let schema = schema.context("strategy schema unavailable")?;
    // Work on a copy until every field validates and the previous snapshot still matches.
    let mut next = full.clone();
    let preview = transform(
        &mut next,
        schema,
        action,
        Some((at, expected)),
        schema_current,
    )?;
    let sent_ids: Vec<u64> = match action {
        // Every listed strategy's whole before AND after, unchanged ones included: one of them
        // moving during the preview's lifetime refuses the batch.
        Action::StrategyEdit { .. } => {
            ensure!(
                preview["strategies"] == expected["strategies"],
                "a strategy changed since preview; read and preview again, nothing was sent"
            );
            changed_ids(&preview)
        }
        _ => {
            ensure!(
                preview["before"] == expected["before"]
                    && preview["after"] == expected["after"]
                    && preview["kind_offer"] == expected["kind_offer"],
                "strategy changed since preview; read and preview again"
            );
            match action {
                Action::StrategyCreate { .. } => {
                    super::ids::parse(&preview["id"]).into_iter().collect()
                }
                _ => Vec::new(),
            }
        }
    };
    let sent = sent_ids
        .iter()
        .filter_map(|id| next.iter().find(|strategy| strategy.strategy_id == *id))
        .map(|strategy| SentRevision {
            id: strategy.strategy_id,
            version: strategy.strategy_ver,
            last_date: strategy.last_date,
        })
        .collect();
    *full = next;
    Ok((preview, sent))
}

/// The strategies a strategy-edit preview actually changes, in the order the client listed them.
fn changed_ids(preview: &Value) -> Vec<u64> {
    preview["strategies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|strategy| strategy["unchanged"] != true)
        .filter_map(|strategy| super::ids::parse(&strategy["id"]).ok())
        .collect()
}

/// Most strategies one edit names. A short preview of this many two-field edits stays far
/// inside the Station's 128 KB response budget, which remains the backstop for wider edits.
pub(super) const MAX_BATCH: usize = 500;

/// Refuse a batch that is empty, too long or names a strategy twice, before anything is built.
///
/// A repeated id would make the second entry silently win over the first in one submission.
fn check_batch(edits: &[StrategyFieldEdit]) -> Result<()> {
    ensure!(
        !edits.is_empty() && edits.len() <= MAX_BATCH,
        "edits must list 1..{MAX_BATCH} strategies of this core"
    );
    let mut seen = std::collections::HashSet::with_capacity(edits.len());
    for edit in edits {
        ensure!(
            seen.insert(edit.id),
            "strategy {} is listed twice; merge its fields into one entry",
            edit.id
        );
    }
    Ok(())
}

/// Whether two preview rows hold the same strategy apart from its revision stamp.
///
/// The editor never moves the revision, so equal content means the edit asks for what the core
/// already holds, and sending it would only start a confirmation for nothing.
fn same_content(before: &Value, after: &Value) -> bool {
    ["kind", "checked", "path", "fields"]
        .iter()
        .all(|key| before[key] == after[key])
}

/// Apply one strategy's part of an edit to its current snapshot.
///
/// Args:
///     full: The core's whole set as this batch has rebuilt it so far, so a rename checks
///         against the names earlier entries already gave.
///     schema: The core's live strategy schema.
///     edit: The fields, flag and folder asked for.
///
/// Returns:
///     The strategy's row before the edit and its edited snapshot, revision untouched.
fn edit_one(
    full: &[StrategySnapshot],
    schema: &StrategySchema,
    edit: &StrategyFieldEdit,
    schema_current: bool,
) -> Result<(Value, StrategySnapshot, Option<Value>)> {
    let StrategyFieldEdit {
        id,
        fields,
        checked,
        path,
    } = edit;
    let old = full
        .iter()
        .find(|s| s.strategy_id == *id)
        .context("strategy not found")?;
    // Only a rename is judged: an edit that keeps its name must stay possible even on a pair
    // that already shares one, or the duplicate could never be fixed from here.
    if let Some(next) = fields.get("StrategyName") {
        let next = next.as_str().context("StrategyName must be a string")?;
        if old.strategy_name().map(str::trim) != Some(next.trim()) {
            ensure_name_free(full, Some(*id), next)?;
        }
    }
    let mut base = old.clone();
    let mut offer = None;
    if let Some(signal) = fields.get("SignalType") {
        let name = signal.as_str().context("SignalType must be a string")?;
        let kind = schema
            .kinds
            .iter()
            .find(|k| k.name == name)
            .context("unknown strategy kind")?
            .kind();
        if kind != old.kind() {
            offer = Some(schema_view::pick_kind(schema, kind, schema_current)?);
        }
        base = StrategySnapshot::new(
            base.strategy_id,
            base.strategy_ver,
            base.last_date,
            base.checked,
            kind,
            base.path,
            base.fields,
        );
    }
    let mut editor = StrategyEditor::from_snapshot(schema, &base)?;
    edit_fields(&mut editor, schema, fields, schema_current)?;
    if let Some(checked) = checked {
        editor.set_checked(*checked);
    }
    if let Some(path) = path {
        editor.set_path(path.clone());
    }
    Ok((row(old), editor.into_snapshot(), offer))
}

/// Put one changed snapshot into the set, stamped for the wire when this is the submission.
fn replace(full: &mut Vec<StrategySnapshot>, mut changed: StrategySnapshot, now: Option<u64>) {
    if let Some(now) = now {
        changed.last_date = now.max(changed.last_date.saturating_add(1));
    }
    let id = changed.strategy_id;
    if let Some(existing) = full.iter_mut().find(|s| s.strategy_id == id) {
        *existing = changed;
    } else {
        full.push(changed);
    }
}

/// What a submission can and cannot promise, stated in every strategy preview.
const LIMITS: &str = "No server-side compare-and-swap. An external edit after submission can \
                      still race. Settings confirmation does not confirm BUY replacement.";

/// Draw a fresh ID for a preview, or validate the retained preview ID before building its row.
fn create_id(full: &[StrategySnapshot], expected: Option<&Value>) -> Result<u64> {
    if let Some(expected) = expected {
        let id = super::ids::parse(&expected["id"])?;
        ensure!(
            id != 0 && full.iter().all(|row| row.strategy_id != id),
            "strategy ID is unavailable; preview again"
        );
        Ok(id)
    } else {
        let mut reserved = full.iter().map(|row| row.strategy_id).collect();
        Ok(moon_strategy_ops::ops::create::allocate_strategy_id(
            &mut reserved,
        ))
    }
}

/// Build one complete, validated replacement without overwriting untouched or future fields.
fn transform(
    full: &mut Vec<StrategySnapshot>,
    schema: &StrategySchema,
    action: &Action,
    apply: Option<(&EditTime, &Value)>,
    schema_current: bool,
) -> Result<Value> {
    let now = apply.map(|(at, _)| at.ms);
    let (before, changed, offer) = match action {
        Action::StrategyEdit {
            edits,
            apply_to_orders,
        } => {
            check_batch(edits)?;
            let mut strategies = Vec::with_capacity(edits.len());
            for edit in edits {
                // Any entry failing fails the batch; the id says which, and nothing is sent.
                // The cause goes into the one message: callers pass errors on with `to_string`,
                // which would drop it if it sat in an anyhow context chain.
                let (before, mut changed, offer) = edit_one(full, schema, edit, schema_current)
                    .map_err(|cause| {
                        anyhow::anyhow!(
                            "strategy {}: {cause:#}; edit refused, nothing was sent",
                            edit.id
                        )
                    })?;
                let after = row(&changed);
                let unchanged = same_content(&before, &after);
                if !unchanged {
                    // After the preview rows are built: both passes must describe the same edit,
                    // and only the submission has a time.
                    if let (Some((at, _)), Some(old)) =
                        (apply, full.iter().find(|s| s.strategy_id == edit.id))
                    {
                        date_edit(Some(schema), &old.fields, &mut changed, &at.minute);
                    }
                    // Into the set now, so a later entry's rename sees this one's name.
                    replace(full, changed, now);
                }
                strategies.push(
                    json!({"id":edit.id.to_string(),"before":before,"after":after,
                    "unchanged":unchanged,"kind_offer":offer}),
                );
            }
            ensure!(
                strategies
                    .iter()
                    .any(|strategy| strategy["unchanged"] != true),
                "every listed strategy already holds these values; nothing to send"
            );
            validate_paths(full)?;
            return Ok(
                json!({"strategies":strategies,"apply_to_orders":apply_to_orders,
                "limits":LIMITS}),
            );
        }
        Action::StrategyCreate {
            strategy_kind,
            name,
            path,
            fields,
        } => {
            ensure!(
                !name.trim().is_empty() && name.len() <= 128,
                "strategy name must contain 1..128 bytes"
            );
            ensure_name_free(full, None, name)?;
            let id = create_id(full, apply.map(|(_, expected)| expected))?;
            let kind = StrategyKind::from_ordinal(*strategy_kind);
            let offer = schema_view::pick_kind(schema, kind, schema_current)?;
            let kind_name = schema
                .kind_name_for_strategy_kind(kind)
                .context("unknown strategy kind")?;
            ensure!(
                fields
                    .get("SignalType")
                    .is_none_or(|value| value.as_str() == Some(kind_name)),
                "strategy_kind and SignalType select different kinds"
            );
            ensure!(
                fields
                    .get("StrategyName")
                    .is_none_or(|value| value.as_str() == Some(name)),
                "name and StrategyName select different names"
            );
            let mut editor = StrategyEditor::new(schema, id, kind, path.clone())?;
            edit_fields(&mut editor, schema, fields, schema_current)?;
            editor.set_string("StrategyName", name.clone())?;
            editor.set_string("SignalType", kind_name)?;
            editor.set_checked(false);
            let mut made = editor.into_snapshot();
            // Preview identity is stable; the wall clock is applied only at submission.
            made.last_date = 0;
            // The editor stamps format 1, which the core would convert as an old strategy file —
            // a MoonShot would lose its TriggerKeyBuy (#1286). Stamped like every other create.
            made.strategy_ver = crate::feed::live::revision_stamp(full);
            (json!({"next_id":id.to_string()}), made, offer)
        }
        Action::StrategyDelete { id } => {
            let old = full
                .iter()
                .find(|s| s.strategy_id == *id)
                .context("strategy not found")?;
            ensure!(
                !old.checked,
                "uncheck the strategy and observe confirmation before deleting it"
            );
            return Ok(json!({"before":row(old),"after":null,"id":id.to_string(),"delete":true}));
        }
        _ => bail!("not a strategy action"),
    };
    let after = row(&changed);
    let id = changed.strategy_id;
    replace(full, changed, now);
    validate_paths(full)?;
    Ok(
        json!({"before":before,"after":after,"id":id.to_string(),"limits":LIMITS,"kind_offer":offer}),
    )
}

/// Refuse a strategy name another strategy on this core already carries.
///
/// A rule of the Station's automation path only, not of the core: the core accepts two strategies
/// of one name, but `UseHookStrategy` names its MoonHook BY NAME, and with a Manual and a hook
/// both called the same the core priced orders off the Manual's parameters instead of the hook's.
/// A person may still make such a pair in MoonBot; the Station's AI client may not.
///
/// Matching trims surrounding whitespace and ignores case. Whether the core's own name lookup
/// folds case is not known, so the guard takes the stricter reading: refusing `fast - 1` beside
/// `Fast - 1` costs an AI client one other name, while letting it through could rebuild the very
/// collision this exists to stop. `own` is the strategy being renamed, which never collides with
/// itself. An empty name collides with nothing; the callers bound the name themselves.
fn ensure_name_free(full: &[StrategySnapshot], own: Option<u64>, name: &str) -> Result<()> {
    let wanted = name.trim();
    if wanted.is_empty() {
        return Ok(());
    }
    let folded = wanted.to_lowercase();
    if let Some(other) = full.iter().find(|s| {
        Some(s.strategy_id) != own
            && s.strategy_name()
                .is_some_and(|n| n.trim().to_lowercase() == folded)
    }) {
        bail!(
            "strategy name {wanted:?} is already used by strategy {} on this core; pick another \
             name (UseHookStrategy and other references resolve strategies by name)",
            other.strategy_id
        );
    }
    Ok(())
}

/// A full submission carries every path, including those on rows the edit did not touch.
fn validate_paths(full: &[StrategySnapshot]) -> Result<()> {
    if let Err(error) =
        moonproto::validate_strategy_folder_paths(full.iter().map(|row| row.path.as_ref()))
    {
        for row in full {
            if moonproto::split_strategy_path(&row.path).is_err() {
                bail!("strategy {}: {error}", row.strategy_id);
            }
        }
        return Err(error.into());
    }
    Ok(())
}

/// Let ActiveLib validate existence, kind visibility, exact type and numeric representation.
/// The public TriggerKey domain is narrower than its live Int32 field type.
fn edit_fields(
    editor: &mut StrategyEditor<'_>,
    schema: &StrategySchema,
    fields: &std::collections::BTreeMap<String, Value>,
    schema_current: bool,
) -> Result<()> {
    ensure!(fields.len() <= 256, "too many fields in one edit");
    for (name, input) in fields {
        let field = schema
            .field(name)
            .with_context(|| format!("unknown field {name}"))?;
        match field.type_id {
            StrategyFieldType::Bool => {
                editor.set_bool(name, input.as_bool().context("expected boolean")?)?
            }
            StrategyFieldType::String => {
                let text = input.as_str().context("expected string")?;
                ensure!(text.len() <= 16_384, "strategy string too long");
                if schema_current {
                    schema_view::check_static_choice(
                        field,
                        text,
                        editor.snapshot().fields.get(name),
                    )?;
                }
                editor.set_string(name, text)?;
            }
            StrategyFieldType::Int64 => {
                let integer = if let Some(text) = input.as_str() {
                    text.parse()?
                } else {
                    input.as_i64().context("expected exact Int64")?
                };
                editor.set_value(name, FieldValue::Int64(integer))?;
            }
            StrategyFieldType::UInt64 => {
                let integer = if let Some(text) = input.as_str() {
                    text.parse()?
                } else {
                    input.as_u64().context("expected exact UInt64")?
                };
                editor.set_value(name, FieldValue::UInt64(integer))?;
            }
            StrategyFieldType::Int32 if name == "TriggerKey" => {
                let saved = match editor.snapshot().fields.get(name) {
                    Some(FieldValue::Int32(saved)) => Some(f64::from(*saved)),
                    _ => None,
                };
                editor.set_number(name, input.as_f64().context("expected number")?)?;
                let key = editor.number(name)?;
                // Preserve an explicitly retained legacy value when editing other fields.
                let max = f64::from(crate::feed::trigger_keys::KEY_MAX);
                ensure!(
                    (0.0..=max).contains(&key) || saved == Some(key),
                    "TriggerKey must be between 0 and {max} inclusive (0 turns it off)"
                );
            }
            _ => editor.set_number(name, input.as_f64().context("expected number")?)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
