//! Exact strategy reads and schema-validated edits; formatting never participates in a write.

use anyhow::{Context, Result, bail, ensure};
use moonproto::{
    FieldValue, MoonClient, StrategyEditor, StrategyFieldType, StrategyKind, StrategySchema,
    StrategySnapshot,
};
use serde_json::{Value, json};

use super::{Action, SentRevision, StrategyFieldEdit};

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
        .filter(|f| kind.is_none_or(|k| f.visible_for_strategy_kind(StrategyKind::from_ordinal(k))))
        .filter(|f| field_matches(&f.name, name, prefix));
    let mut answer = schema_page(fields, offset, |f| {
        json!({
            "name":f.name,"type":f.type_id.name(),"default":f.default_value.as_ref().map(value),
            "visible_kinds":f.visible_strategy_kinds().map(|k| k.ordinal()).collect::<Vec<_>>(),
            "static_choices":f.static_picklist,"dynamic_choices":f.dynamic_picklist.as_ref().map(|p| p.values_from_snapshots(snapshot.strategy_snapshots())),
            "layout":format!("{:?}",f.layout)
        })
    });
    answer["format_version"] = json!(schema.format_version);
    answer["kinds"] = json!(
        schema
            .kinds
            .iter()
            .map(|k| json!({"id":k.ordinal(),"name":k.name}))
            .collect::<Vec<_>>()
    );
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

/// A stopped engine also confirms inactivity on older cores without per-strategy membership.
fn execution_state(state: &moonproto::state::StratsState, id: u64) -> (Option<bool>, &'static str) {
    activity(
        state.active_strategy_ids().as_deref(),
        state.strategies_running(),
        id,
    )
}

/// Whether a strategy runs, and on what evidence: per-strategy membership, or a stopped engine
/// on a core that reports no membership.
fn activity(
    members: Option<&[u64]>,
    engine: Option<bool>,
    id: u64,
) -> (Option<bool>, &'static str) {
    match members {
        Some(ids) => (Some(ids.binary_search(&id).is_ok()), "active_strategy_ids"),
        None if engine == Some(false) => (Some(false), "global_engine_stopped"),
        None => (None, "membership_unavailable"),
    }
}

/// Whether the snapshot's runtime state may be reported as current: a runtime packet was seen on
/// the connection proof `snapshot` still belongs to, or the core reports no exchange code, so no
/// proof can ever exist and its retained state is read as before proofs did.
fn runtime_current(
    client: &MoonClient,
    snapshot: &moonproto::MoonStateSnapshot,
    observed: Option<&super::ConnectionOrigin>,
) -> bool {
    snapshot.server_info().exchange_code.is_none()
        || observed.is_some_and(|origin| origin.matches(client, snapshot))
}

/// Attach the independently observed runtime state to a saved strategy row.
fn annotate_runtime(
    row: &mut Value,
    members: Option<&[u64]>,
    engine: Option<bool>,
    id: u64,
    pending_edit: bool,
    current: bool,
) {
    let (active, source) = if current {
        activity(members, engine, id)
    } else {
        (None, "awaiting_current_runtime")
    };
    row["active"] = json!(active);
    row["active_source"] = json!(source);
    row["pending_edit"] = json!(pending_edit);
}

/// Recheck live execution and selection at submission; older cores do not guard active deletion.
pub(crate) fn require_deletable(state: &moonproto::state::StratsState, id: u64) -> Result<()> {
    ensure!(
        state.snapshot(id).is_some_and(|s| !s.checked)
            && execution_state(state, id).0 == Some(false),
        "the core must confirm the strategy is stopped and unchecked before deletion"
    );
    Ok(())
}

/// Read retained core state; unresolved local desired values are not passed off as applied values.
pub(super) fn read(
    client: &MoonClient,
    id: Option<u64>,
    offset: usize,
    observed: Option<&super::ConnectionOrigin>,
) -> Result<Value> {
    let snapshot = client.snapshot().context("no live snapshot")?;
    let schema = snapshot.strats().strategy_schema();
    let current = runtime_current(client, &snapshot, observed);
    let members = snapshot.strats().active_strategy_ids();
    let engine = snapshot.strats().strategies_running();
    strategy_page(
        snapshot
            .strategy_snapshots()
            .filter(|s| id.is_none_or(|id| s.strategy_id == id)),
        id.is_some(),
        offset,
        |s| {
            let mut result = if id.is_some() {
                row(s)
            } else {
                let mut item = json!({"id":s.strategy_id.to_string(),"name":s.fields.get("StrategyName").map(value),"kind":s.kind().ordinal(),"checked":s.checked,"path":s.path});
                if let Some(kind) = schema.and_then(|schema| {
                    schema
                        .kinds
                        .iter()
                        .find(|k| k.ordinal() == s.kind().ordinal())
                }) {
                    item["kind_name"] = json!(kind.name);
                }
                item
            };
            annotate_runtime(
                &mut result,
                members.as_deref(),
                engine,
                s.strategy_id,
                snapshot.strategy_edit(s.strategy_id).is_some(),
                current,
            );
            result
        },
    )
}

/// Look ahead once for lists, including full 50-row final pages. Retain the legacy numeric offset.
fn strategy_page<T>(
    rows: impl Iterator<Item = T>,
    single: bool,
    offset: usize,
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
        "strategy not found in the current snapshot; refresh strategy_list on the same core before selecting an id"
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
    observed: Option<&super::ConnectionOrigin>,
) -> Result<Value> {
    let snapshot = client.snapshot().context("no live snapshot")?;
    let strategy = snapshot
        .strategy_snapshots()
        .find(|s| s.strategy_id == id)
        .context("strategy not found in the current snapshot; refresh strategy_list on the same core before selecting an id")?;
    let schema = snapshot.strats().strategy_schema();
    let mut result = row(strategy);
    let current = runtime_current(client, &snapshot, observed);
    annotate_runtime(
        &mut result,
        snapshot.strats().active_strategy_ids().as_deref(),
        snapshot.strats().strategies_running(),
        id,
        snapshot.strategy_edit(id).is_some(),
        current,
    );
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
        json!({"source":"ActiveLib core snapshot","next_offset":1,"strategies":[result],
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
        if status
            .keys()
            .any(|previous: &String| previous.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let saved = fields.keys().any(|field| field.eq_ignore_ascii_case(name));
        let schema = lookup(name);
        let applicable = schema
            .as_ref()
            .and_then(|field| field.as_ref().map(|(visible, _)| *visible));
        let mut state = json!({"applicable":applicable});
        if saved {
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
        status.insert(name.clone(), state);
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

/// A preview refuses to compete with an existing local edit of the same strategy.
pub(super) fn preview(client: &MoonClient, action: &Action) -> Result<Value> {
    let snapshot = client.snapshot().context("no live snapshot")?;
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
            require_deletable(snapshot.strats(), *id)?;
            ensure!(
                snapshot.strategy_edit(*id).is_none(),
                "strategy already has a pending edit; observe its result first"
            );
        }
        Action::StrategyCreate { .. } => ensure!(
            snapshot.strats().strategy_edits().next().is_none(),
            "wait for pending strategy edits before creating a strategy"
        ),
        _ => {}
    }
    let mut full = snapshot.strategy_snapshot_vec();
    transform(&mut full, schema, action, None)
}

/// Rebuild on the effective full set (including pending edits), checking the complete preview first.
///
/// Returns:
///     The rebuilt preview and the revisions it puts on the wire: every strategy an edit
///     changes, the strategy a create makes, nothing for a delete.
pub(crate) fn apply(
    full: &mut Vec<StrategySnapshot>,
    schema: Option<&StrategySchema>,
    action: &Action,
    expected: &Value,
    now: u64,
) -> Result<(Value, Vec<SentRevision>)> {
    let schema = schema.context("strategy schema unavailable")?;
    // Work on a copy until every field validates and the previous snapshot still matches.
    let mut next = full.clone();
    let preview = transform(&mut next, schema, action, Some(now))?;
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
                preview["before"] == expected["before"] && preview["after"] == expected["after"],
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
) -> Result<(Value, StrategySnapshot)> {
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
    if let Some(signal) = fields.get("SignalType") {
        let name = signal.as_str().context("SignalType must be a string")?;
        let kind = schema
            .kinds
            .iter()
            .find(|k| k.name == name)
            .context("unknown strategy kind")?
            .kind();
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
    edit_fields(&mut editor, schema, fields)?;
    if let Some(checked) = checked {
        editor.set_checked(*checked);
    }
    if let Some(path) = path {
        validate_path(path)?;
        editor.set_path(path.clone());
    }
    Ok((row(old), editor.into_snapshot()))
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

/// Build one complete, validated replacement without overwriting untouched or future fields.
fn transform(
    full: &mut Vec<StrategySnapshot>,
    schema: &StrategySchema,
    action: &Action,
    now: Option<u64>,
) -> Result<Value> {
    let (before, changed) = match action {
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
                let (before, changed) = edit_one(full, schema, edit).map_err(|cause| {
                    anyhow::anyhow!(
                        "strategy {}: {cause:#}; edit refused, nothing was sent",
                        edit.id
                    )
                })?;
                let after = row(&changed);
                let unchanged = same_content(&before, &after);
                if !unchanged {
                    // Into the set now, so a later entry's rename sees this one's name.
                    replace(full, changed, now);
                }
                strategies.push(
                    json!({"id":edit.id.to_string(),"before":before,"after":after,
                    "unchanged":unchanged}),
                );
            }
            ensure!(
                strategies
                    .iter()
                    .any(|strategy| strategy["unchanged"] != true),
                "every listed strategy already holds these values; nothing to send"
            );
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
            validate_path(path)?;
            ensure!(
                !name.trim().is_empty() && name.len() <= 128,
                "strategy name must contain 1..128 bytes"
            );
            ensure_name_free(full, None, name)?;
            let id = full
                .iter()
                .map(|s| s.strategy_id)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .context("strategy ID exhausted")?;
            let kind = StrategyKind::from_ordinal(*strategy_kind);
            let mut editor = StrategyEditor::new(schema, id, kind, path.clone())?;
            edit_fields(&mut editor, schema, fields)?;
            editor.set_string("StrategyName", name.clone())?;
            let kind_name = schema
                .kind_name_for_strategy_kind(kind)
                .context("unknown strategy kind")?;
            editor.set_string("SignalType", kind_name)?;
            editor.set_checked(false);
            let mut made = editor.into_snapshot();
            // Preview identity is stable; the wall clock is applied only at submission.
            made.last_date = 0;
            // The editor stamps format 1, which the core would convert as an old strategy file —
            // a MoonShot would lose its TriggerKeyBuy (#1286). Stamped like every other create.
            made.strategy_ver = crate::feed::live::revision_stamp(full);
            (json!({"next_id":id.to_string()}), made)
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
    Ok(json!({"before":before,"after":after,"id":id.to_string(),"limits":LIMITS}))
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

/// A folder is a logical strategy path, never a filesystem path or implicit delete operation.
fn validate_path(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 512 && !path.chars().any(char::is_control),
        "invalid strategy folder path"
    );
    Ok(())
}

/// Let ActiveLib validate existence, kind visibility, exact type and numeric representation.
fn edit_fields(
    editor: &mut StrategyEditor<'_>,
    schema: &StrategySchema,
    fields: &std::collections::BTreeMap<String, Value>,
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
            _ => editor.set_number(name, input.as_f64().context("expected number")?)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
