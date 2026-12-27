//! Pure helpers for Strategies-window selection, schema intersections, field values and edits,
//! memo/formula classification, folder-tree construction, and folder counts. These functions
//! perform UI-independent calculations over `StrategiesView` and `CoreStore`; rendering methods
//! live in [`super`].

use std::collections::{HashMap, HashSet};

use moon_core::feed::{
    SchemaField, SchemaFieldUi, SchemaSection, StrategyEditPhase, StrategyEditRow, StrategyRow,
};
use moon_core::session::{CoreId, CoreStore};
use moon_core::strat_db::stats::HeadRow;
use moon_core::venue::CoreVenue;

use super::filter::PreparedFilter;
use super::rules::{Rules, Values};
use super::{Key, StrategiesView};
use crate::Backend;
use moon_strategy_ops::path::{path_prefixes, path_segments, path_starts_with};

/// Return whether one core belongs to the singleton's effective Strategies scope.
///
/// Args:
///     workspace: Concrete scoped ids from Auto or Classic membership, or `None` when unscoped.
///     core: Core to test.
///
/// Returns:
///     `true` when the window is unscoped or its current scope includes the core.
pub(super) fn strategy_core_is_visible(workspace: Option<&[CoreId]>, core: CoreId) -> bool {
    workspace.is_none_or(|cores| cores.contains(&core))
}

/// Filter retained strategy keys to the effective singleton scope without mutating the source.
///
/// Args:
///     keys: Retained primary or multi-selection keys.
///     workspace: Concrete scoped ids from Auto or Classic membership, or `None` when unscoped.
///
/// Returns:
///     Only keys whose cores are currently visible.
pub(super) fn visible_strategy_keys(
    keys: impl IntoIterator<Item = Key>,
    workspace: Option<&[CoreId]>,
) -> Vec<Key> {
    keys.into_iter()
        .filter(|(core, _)| strategy_core_is_visible(workspace, *core))
        .collect()
}

/// Resolve the retained primary selection through the effective singleton scope.
pub(super) fn selected_key(st: &StrategiesView) -> Option<Key> {
    st.selected
        .filter(|(core, _)| strategy_core_is_visible(st.workspace_cores.as_deref(), *core))
}

/// Return connected strategy-tree roots constrained to the singleton display scope when present.
pub(super) fn visible_strategy_cores(
    st: &StrategiesView,
    backend: &Backend,
) -> moon_core::session::core_order::OrderedCores {
    moon_core::session::core_order::CoreOrder::new(&backend.config)
        .from_sessions(backend.session.sessions(), |session| {
            strategy_core_is_visible(st.workspace_cores.as_deref(), session.id)
        })
}

/// Return the folder CURSOR — the node last clicked or keyed to — while its core is visible.
///
/// This is what a paste or a create targets, so it stays a single node even though the selection
/// is now a set: "put it where I last pointed" has exactly one answer.
pub(super) fn selected_folder(st: &StrategiesView) -> Option<(CoreId, String)> {
    st.folder_anchor
        .clone()
        .filter(|(core, _)| strategy_core_is_visible(st.workspace_cores.as_deref(), *core))
}

/// Return every selected folder whose core is visible, in the order the tree DRAWS them.
///
/// Ordered off `nav_order` rather than by `CoreId`, because a raw id order is not the order the
/// operator sees: `CoreOrder` ranks cores by the configured sort mode, and clipboard content and
/// multi-core dispatch both have to follow the visible tree. A node the current frame did not draw
/// keeps its selection but sorts last, so it can still be acted on without inventing a position
/// for it.
pub(super) fn selected_folders(st: &StrategiesView) -> Vec<(CoreId, String)> {
    let mut out: Vec<(CoreId, String)> = st
        .folder_sel
        .iter()
        .filter(|(core, _)| strategy_core_is_visible(st.workspace_cores.as_deref(), *core))
        .cloned()
        .collect();
    let drawn_at = |key: &(CoreId, String)| {
        st.nav_order.iter().position(|node| match node {
            super::tree::ops::NavNode::Core(core) => *core == key.0 && key.1.is_empty(),
            super::tree::ops::NavNode::Folder(core, path) => *core == key.0 && *path == key.1,
            _ => false,
        })
    };
    out.sort_by_cached_key(|key| {
        (
            drawn_at(key).unwrap_or(usize::MAX),
            key.0,
            key.1.to_lowercase(),
            key.1.clone(),
        )
    });
    out
}

/// Count staged checkbox changes that the current workspace may display and apply.
pub(super) fn staged_count(st: &StrategiesView) -> usize {
    st.staged
        .keys()
        .filter(|(core, _)| strategy_core_is_visible(st.workspace_cores.as_deref(), *core))
        .count()
}

/// Count field drafts that the current workspace may display and apply.
pub(super) fn field_edit_count(st: &StrategiesView) -> usize {
    st.field_edits
        .keys()
        .filter(|(core, _, _)| strategy_core_is_visible(st.workspace_cores.as_deref(), *core))
        .count()
}

/// Find a strategy row in the core store.
pub(crate) fn row(store: &CoreStore, core: CoreId, id: u64) -> Option<&StrategyRow> {
    store.core(core)?.strategies.iter().find(|s| s.id == id)
}

/// Revision-keyed lookup and shared ownership for one core's selected strategy rows.
///
/// The index preserves the store's first-match behavior for duplicate ids. Shared rows are cloned
/// lazily, once per strategy revision, so parameter renderers can own a selection without copying
/// its field vectors on every frame.
#[derive(Default)]
pub(super) struct StrategyRowCache {
    revision: u64,
    ready: bool,
    rows_addr: usize,
    rows_len: usize,
    indices: HashMap<u64, usize>,
    shared: HashMap<u64, std::sync::Arc<StrategyRow>>,
}

impl StrategyRowCache {
    /// Refresh after a new revision or a replacement allocation with the same revision.
    fn sync(&mut self, core: &moon_core::session::store::CoreData) {
        let rows_addr = core.strategies.as_ptr() as usize;
        let rows_len = core.strategies.len();
        if self.ready
            && self.revision == core.strategies_rev
            && self.rows_addr == rows_addr
            && self.rows_len == rows_len
        {
            return;
        }
        self.revision = core.strategies_rev;
        self.rows_addr = rows_addr;
        self.rows_len = rows_len;
        self.indices = core
            .strategies
            .iter()
            .enumerate()
            .map(|(index, row)| (row.id, index))
            .fold(HashMap::new(), |mut indices, (id, index)| {
                indices.entry(id).or_insert(index);
                indices
            });
        self.shared.clear();
        self.ready = true;
    }

    /// Resolve a row by id in constant expected time after one index build per revision.
    fn row<'a>(
        &mut self,
        core: &'a moon_core::session::store::CoreData,
        id: u64,
    ) -> Option<&'a StrategyRow> {
        self.sync(core);
        core.strategies.get(*self.indices.get(&id)?)
    }

    /// Resolve a row for a retained renderer, cloning its contents only on the first request.
    fn shared_row(
        &mut self,
        core: &moon_core::session::store::CoreData,
        id: u64,
    ) -> Option<std::sync::Arc<StrategyRow>> {
        self.sync(core);
        let row = core.strategies.get(*self.indices.get(&id)?)?;
        Some(
            self.shared
                .entry(id)
                .or_insert_with(|| std::sync::Arc::new(row.clone()))
                .clone(),
        )
    }
}

/// Find a selected live row through the window's revision-keyed index.
fn selection_row<'a>(
    st: &StrategiesView,
    store: &'a CoreStore,
    core: CoreId,
    id: u64,
) -> Option<&'a StrategyRow> {
    let data = store.core(core)?;
    st.row_cache
        .borrow_mut()
        .entry(core)
        .or_default()
        .row(data, id)
}

/// Find a selected live row for a renderer that must own it beyond the store borrow.
fn selection_shared_row(
    st: &StrategiesView,
    store: &CoreStore,
    core: CoreId,
    id: u64,
) -> Option<std::sync::Arc<StrategyRow>> {
    let data = store.core(core)?;
    st.row_cache
        .borrow_mut()
        .entry(core)
        .or_default()
        .shared_row(data, id)
}

/// Return the primary selected strategy row.
/// When the Versions panel selects a persisted read-only snapshot, returns its synthetic row built
/// from `raw_json` so the sections and parameters panels display that snapshot instead of live mode.
pub(super) fn selected_row<'a>(
    st: &'a StrategiesView,
    store: &'a CoreStore,
) -> Option<&'a StrategyRow> {
    if let Some((_, r)) = st.version_override() {
        return Some(r);
    }
    let (core, id) = selected_key(st)?;
    row(store, core, id)
}

/// Return multi-selected keys, or the primary selection when the set is empty.
pub(super) fn selected_keys(st: &StrategiesView) -> Vec<Key> {
    let retained: Vec<Key> = if st.sel.is_empty() {
        st.selected.into_iter().collect()
    } else {
        st.sel.iter().copied().collect()
    };
    visible_strategy_keys(retained, st.workspace_cores.as_deref())
}

/// Resolve every selected row through the window's per-revision indices.
pub(super) fn multi_row_pairs<'a>(
    st: &'a StrategiesView,
    store: &'a CoreStore,
) -> Vec<(Key, &'a StrategyRow)> {
    // A persisted snapshot view is read-only, supports one selection, and supplies the sole row.
    if let Some((key, r)) = st.version_override() {
        return vec![(key, r)];
    }
    selected_keys(st)
        .iter()
        .filter_map(|(c, id)| selection_row(st, store, *c, *id).map(|row| ((*c, *id), row)))
        .collect()
}

/// Share every selected row with the parameter renderer without cloning field vectors per frame.
pub(super) fn multi_row_pairs_shared(
    st: &StrategiesView,
    store: &CoreStore,
) -> Vec<(Key, std::sync::Arc<StrategyRow>)> {
    if let Some((key, row)) = st.version_override() {
        return vec![(key, std::sync::Arc::new(row.clone()))];
    }
    selected_keys(st)
        .into_iter()
        .filter_map(|(core, id)| {
            selection_shared_row(st, store, core, id).map(|row| ((core, id), row))
        })
        .collect()
}

/// Return whether selected strategies have different kinds, which hides the SignalType editor.
pub(super) fn kinds_differ(st: &StrategiesView, store: &CoreStore) -> bool {
    let mut kind: Option<u8> = None;
    for (c, id) in selected_keys(st) {
        if let Some(r) = selection_row(st, store, c, id) {
            match kind {
                None => kind = Some(r.kind_ordinal),
                Some(k) if k != r.kind_ordinal => return true,
                _ => {}
            }
        }
    }
    false
}

/// Return one kind's editor sections from a core's schema.
pub(super) fn kind_sections(store: &CoreStore, core: CoreId, ord: u8) -> Option<&[SchemaSection]> {
    let kind = store
        .core(core)?
        .schema
        .as_ref()?
        .kinds
        .iter()
        .find(|k| k.ordinal == ord)?;
    Some(&kind.sections)
}

/// Return lowercase field names from core `core`'s schema for kind ordinal `ord`.
pub(super) fn kind_field_set(store: &CoreStore, core: CoreId, ord: u8) -> HashSet<String> {
    kind_sections(store, core, ord)
        .map(|sections| {
            sections
                .iter()
                .flat_map(|s| &s.fields)
                .map(|f| f.name.to_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

/// Return lowercase fields present in every selected strategy kind's schema.
/// Returns `None` for a single selection, meaning no intersection restriction applies.
pub(super) fn common_fields(st: &StrategiesView, store: &CoreStore) -> Option<HashSet<String>> {
    let keys = selected_keys(st);
    if keys.len() <= 1 {
        return None;
    }
    // Selections are usually many strategies of ONE kind, and each `kind_field_set` call lowercases
    // every field name in that kind's schema. Resolve each kind once instead of once per row.
    let mut by_kind: HashMap<(CoreId, u8), HashSet<String>> = HashMap::new();
    let mut acc: Option<HashSet<String>> = None;
    for (c, id) in keys {
        let Some(r) = selection_row(st, store, c, id) else {
            continue;
        };
        let set = by_kind
            .entry((c, r.kind_ordinal))
            .or_insert_with(|| kind_field_set(store, c, r.kind_ordinal));
        acc = Some(match acc {
            None => set.clone(),
            Some(a) => a.intersection(set).cloned().collect(),
        });
    }
    acc
}

/// Build dependency strings for the selected strategy, keyed by lowercase field name.
/// Values come from stored fields, pending edits, or schema defaults without display normalization.
pub(super) fn selected_values(st: &StrategiesView, store: &CoreStore) -> Values {
    match selected_row(st, store) {
        Some(row) => row_values(st, selected_key(st), row, selected_sections(st, store)),
        None => Values::new(),
    }
}

/// Dependency strings of one strategy: its stored fields, this window's drafts for `key`, then
/// its kind's schema defaults — the values `Rules::field_active` judges a field by.
pub(super) fn row_values(
    st: &StrategiesView,
    key: Option<Key>,
    row: &StrategyRow,
    sections: Option<&[SchemaSection]>,
) -> Values {
    let mut v = Values::new();
    for (name, val) in &row.fields {
        v.insert(name.to_lowercase(), val.clone());
    }
    if let Some((core, id)) = key {
        for ((c, sid, name), value) in &st.field_edits {
            if *c == core && *sid == id {
                v.insert(name.to_lowercase(), value.clone());
            }
        }
    }
    for sec in sections.unwrap_or_default() {
        for f in &sec.fields {
            v.entry(f.name.to_lowercase())
                .or_insert_with(|| f.default.clone().unwrap_or_default());
        }
    }
    v
}

/// Return whether a section has more than one dependency-active field and should remain undimmed.
pub(super) fn section_active(rules: &Rules, values: &Values, sec: &SchemaSection) -> bool {
    sec.fields
        .iter()
        .filter(|f| rules.field_active(&f.name, values))
        .count()
        > 1
}

/// Return schema sections for the selected strategy kind, or `None` without a selection or schema.
/// Resolving the kind through [`selected_row`] supports both live rows and synthetic version rows,
/// including deleted strategies that no longer exist in the store.
pub(super) fn selected_sections<'a>(
    st: &'a StrategiesView,
    store: &'a CoreStore,
) -> Option<&'a [SchemaSection]> {
    let (core, _) = selected_key(st)?;
    let cd = store.core(core)?;
    let row = selected_row(st, store)?;
    let schema = cd.schema.as_ref()?;
    let kind = schema
        .kinds
        .iter()
        .find(|k| k.ordinal == row.kind_ordinal)?;
    Some(&kind.sections)
}

/// Return the shared displayed value, or `None` when selected rows disagree.
pub(super) fn merged_value_for_owned(
    st: &StrategiesView,
    rows: &[(Key, std::sync::Arc<StrategyRow>)],
    f: &SchemaField,
    pending: &HashMap<Key, StrategyEditRow>,
) -> Option<String> {
    let mut it = rows
        .iter()
        .map(|(key, row)| edited_field_value(st, *key, row, f, pending.get(key)));
    let first = it.next()?;
    if it.all(|v| v == first) {
        Some(first)
    } else {
        None
    }
}

/// Resolve a field's displayed value, highest tier first: an unsent local draft, then a
/// still-open edit's desired value (only when it actually changes this field, see
/// [`pending_changed_fields`]), then the core-confirmed value.
pub(super) fn edited_field_value(
    st: &StrategiesView,
    key: Key,
    row: &StrategyRow,
    f: &SchemaField,
    pending: Option<&StrategyEditRow>,
) -> String {
    st.field_edits
        .get(&(key.0, key.1, f.name.clone()))
        .cloned()
        .or_else(|| pending_field_value(pending, row, f))
        .unwrap_or_else(|| field_value(row, f))
}

/// Resolve a complete live multi-selection for a list action, or reject it without partial edits.
///
/// Each strategy uses its own schema default and pending/draft value. Rechecking the current
/// selection, field eligibility, and dependency activity also fences delayed dialog submissions.
pub(super) fn list_field_values(
    st: &StrategiesView,
    store: &CoreStore,
    keys: &[Key],
    field: &str,
) -> Option<Vec<(Key, String)>> {
    if st.viewing_version() || keys.len() < 2 {
        return None;
    }
    let mut selected = selected_keys(st);
    selected.sort_unstable();
    let mut captured = keys.to_vec();
    captured.sort_unstable();
    if selected != captured || !st.rules.field_active(field, &selected_values(st, store)) {
        return None;
    }
    keys.iter()
        .map(|&key| {
            let strategy = row(store, key.0, key.1)?;
            let schema = schema_field_in_kind(store, key.0, strategy.kind_ordinal, field)?;
            if !super::actions::list_edit::is_list_field(schema) {
                return None;
            }
            let pending = store.core(key.0)?.strategy_edit(key.1);
            Some((key, edited_field_value(st, key, strategy, schema, pending)))
        })
        .collect()
}

/// Value this field takes from a still-open strategy edit, or `None` when there is no open edit
/// or the edit's desired snapshot does not actually change this field (see
/// [`pending_changed_fields`] for why raw presence in `pending.fields` is not the test).
pub(super) fn pending_field_value(
    pending: Option<&StrategyEditRow>,
    row: &StrategyRow,
    f: &SchemaField,
) -> Option<String> {
    let pending = pending?;
    pending_changed_fields(pending, row, std::slice::from_ref(f))
        .contains(&f.name.to_lowercase())
        .then(|| displayed_field(row, &pending.fields, f))
}

/// Fields this open edit actually changed, compared through `field_value` on BOTH sides.
///
/// A core snapshot OMITS a field equal to its schema default (see `field_value`), so a raw
/// presence or Vec diff between the desired snapshot and the confirmed row would mark every
/// defaulted field as changed by this edit. MoonProto's own `strategy_effectively_equal` /
/// `field_matches` already normalise this when deciding Confirmed vs Adjusted — that
/// comparison is not ours. THIS one, which decides which rows get a marker, is.
pub(super) fn pending_changed_fields(
    pending: &StrategyEditRow,
    row: &StrategyRow,
    fields: &[SchemaField],
) -> HashSet<String> {
    fields
        .iter()
        .filter(|f| displayed_field(row, &pending.fields, f) != field_value(row, f))
        .map(|f| f.name.to_lowercase())
        .collect()
}

/// Return a named strategy field value or its schema default.
pub(super) fn field_value(row: &StrategyRow, f: &SchemaField) -> String {
    displayed_field(row, &row.fields, f)
}

/// Resolve a field for display from either a confirmed or pending snapshot.
/// A numeric edit field with neither value nor default displays `0`; Moonbot cores omit fields equal
/// to their defaults, and an empty numeric input would otherwise be ambiguous. An internal-only
/// kind's `SignalType` displays the unknown-kind fallback without rewriting the stored field.
fn displayed_field(row: &StrategyRow, fields: &[(String, String)], f: &SchemaField) -> String {
    let value = resolved_field(fields, f);
    if value.is_empty() && f.name == super::tree::ops::LAST_EDIT_DATE_FIELD && row.last_edit_ms > 0
    {
        let minute = moon_core::util::display_time::format_minute(
            row.last_edit_ms / 1000,
            &jiff::tz::TimeZone::UTC,
        );
        if !minute.is_empty() {
            return format!("{minute} UTC");
        }
    }
    if moon_core::feed::strategy_kind_is_hidden(row.kind_ordinal)
        && f.name.eq_ignore_ascii_case("SignalType")
    {
        let hidden_name = moon_strategy_ops::fields::hidden_kind_name(&value);
        if hidden_name || value == resolved_field(&row.fields, f) {
            return "Unknown".to_string();
        }
    }
    value
}

/// Shared normalisation behind [`field_value`]: resolve a field from an explicit name/value list,
/// falling back to the schema default the same way moon-core omits a field equal to it.
fn resolved_field(fields: &[(String, String)], f: &SchemaField) -> String {
    let v = fields
        .iter()
        .find(|(n, _)| n == &f.name)
        .map(|(_, v)| v.clone())
        .or_else(|| f.default.clone())
        .unwrap_or_default();
    if v.is_empty() && f.type_name != "String" && matches!(f.ui, SchemaFieldUi::Edit) {
        return "0".to_string();
    }
    v
}

/// Whether a field is part of a still-open edit that actually changes it, and its worst phase
/// across the given rows (`TimedOut` outranks `Pending`) — used only to pick the marker's tone in
/// `field_row`; value resolution goes through [`edited_field_value`] instead.
pub(super) fn field_pending_phase(
    rows: &[(Key, std::sync::Arc<StrategyRow>)],
    pending: &HashMap<Key, StrategyEditRow>,
    f: &SchemaField,
) -> Option<StrategyEditPhase> {
    let mut phase = None;
    for (key, row) in rows {
        let Some(edit) = pending.get(key) else {
            continue;
        };
        if pending_field_value(Some(edit), row, f).is_none() {
            continue;
        }
        phase = match phase {
            Some(StrategyEditPhase::TimedOut) => phase,
            _ => Some(edit.phase),
        };
    }
    phase
}

/// Discard non-hexadecimal characters and parse the final six remaining digits as RGB.
/// Moonbot `AARRGGBB` and plain `RRGGBB` are accepted; fewer than six remaining digits, or a parse
/// failure, produces gray.
pub(super) fn parse_hex_rgb(v: &str) -> [u8; 3] {
    let hex: String = v.trim().chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() < 6 {
        return [128, 128, 128];
    }
    let tail = &hex[hex.len() - 6..];
    let n = u32::from_str_radix(tail, 16).unwrap_or(0x80_80_80);
    crate::design::u32_to_rgb(n)
}

/// Return the hexadecimal prefix before the final RGB digits, usually the `FF` alpha component.
/// The color picker preserves this prefix when replacing the color.
pub(super) fn hex_alpha_prefix(v: &str) -> String {
    let hex: String = v.trim().chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() > 6 {
        hex[..hex.len() - 6].to_string()
    } else {
        String::new()
    }
}

/// Compare displayed field values semantically across case, numeric formatting, and boolean forms.
/// This treats legacy imported `YES` like live `Yes`, and values such as `1` and `1.0` as equal.
pub(super) fn values_equal(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    if let (Ok(x), Ok(y)) = (a.parse::<f64>(), b.parse::<f64>()) {
        return (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0);
    }
    let boolish = |s: &str| match s.to_ascii_lowercase().as_str() {
        "yes" | "true" | "on" => Some(true),
        "no" | "false" | "off" | "" => Some(false),
        _ => None,
    };
    matches!((boolish(a), boolish(b)), (Some(x), Some(y)) if x == y)
}

/// The control `field_row` draws for a schema field.
///
/// ONE table, consulted both by the renderer and by [`draft_rejected`]: while the two matched on
/// `SchemaFieldUi` separately, a new control — or a change to the picklist condition — could be
/// added to the renderer while the rejection marker went on believing the old shape.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FieldControl {
    Checkbox,
    Color,
    /// A dropdown over the schema's own list of values.
    Picklist,
    /// A plain text input: everything else, including a `Combo` whose picklist the core leaves
    /// empty to fill at runtime.
    FreeText,
}

pub(super) fn field_control(f: &SchemaField) -> FieldControl {
    match f.ui {
        // The sound field is a dropdown whatever widget the core declares for it: the terminal
        // has a list for it even when the core sends a bare text field.
        _ if f.name == SOUND_KIND_FIELD => FieldControl::Picklist,
        SchemaFieldUi::Checkbox => FieldControl::Checkbox,
        SchemaFieldUi::Color => FieldControl::Color,
        SchemaFieldUi::Combo if has_picklist(f) => FieldControl::Picklist,
        _ => FieldControl::FreeText,
    }
}

/// The strategy field that names a sound. The core sends its own list for it — Moonbot's sounds
/// folder as the CORE sees it, `NONE` included (measured 2026-09-12: 18 names + `NONE`) — and the
/// terminal adds every sound of its own that list lacks, so a file dropped into the terminal's
/// folder is selectable here, and a name the core's Moonbot knows but this terminal does not is
/// still shown: picking it plays the default and raises the toast that names the file to add.
const SOUND_KIND_FIELD: &str = "SoundKind";

/// Moonbot's spelling of "no sound" in that field.
const SOUND_NONE: &str = "NONE";

/// Whether a combo field draws as a dropdown: the core sent a list. (The sound field is decided
/// before this is consulted.)
fn has_picklist(f: &SchemaField) -> bool {
    !f.picklist.is_empty()
}

/// The rows a picklist field offers. For every field but the sound one, the core's own list. For
/// the sound field: the core's list (or `NONE` alone when it sent none), then every sound of the
/// terminal's that list lacks, then the stored value when nothing answers to it — so the dropdown
/// shows what the strategy holds instead of blanking it, and the next click cannot silently
/// replace a name the user gave in Moonbot. Rows are matched by stem (see [`picklist_row_is`]),
/// so the core's `BABYTOY` and the terminal's embedded `babytoy` are one row. These strings are
/// what a click sends; the missing-file mark is not part of them (see [`picklist_missing_mark`]).
pub(super) fn effective_picklist(f: &SchemaField, value: &str) -> Vec<String> {
    if f.name != SOUND_KIND_FIELD {
        return f.picklist.clone();
    }
    let mut rows = if f.picklist.is_empty() {
        vec![SOUND_NONE.to_string()]
    } else {
        f.picklist.clone()
    };
    if !rows.iter().any(|row| picklist_row_is(f, row, SOUND_NONE)) {
        rows.insert(0, SOUND_NONE.to_string());
    }
    for stem in crate::media::sound::stems() {
        // A file called `none.wav` would draw a second row answering to Moonbot's reserved word;
        // the word wins, the file stays reachable from every other picker.
        if stem.eq_ignore_ascii_case(SOUND_NONE)
            || rows.iter().any(|row| picklist_row_is(f, row, &stem))
        {
            continue;
        }
        rows.push(crate::media::sound::label_of(&stem).unwrap_or(stem));
    }
    let value = value.trim();
    if !value.is_empty() && !rows.iter().any(|row| picklist_row_is(f, row, value)) {
        rows.push(value.to_string());
    }
    rows
}

/// The missing-file mark for one sound-dropdown row, or `None` when the row should look ordinary.
///
/// A mark is the shared `sounds.missing_mark` text. It is display-only: the row value stays the
/// core's spelling, so choosing it still writes that spelling. `NONE` is silence, not a missing
/// file. Until the folder scan lands, nothing is marked — the embedded table cannot say a name
/// is absent. Any other field is untouched.
///
/// Args:
///     field: Schema field that owns the dropdown.
///     option: One row from [`effective_picklist`], or the value the closed trigger shows.
///
/// Returns:
///     The localized mark when this terminal has no file for a sound row, otherwise `None`.
pub(super) fn picklist_missing_mark(field: &SchemaField, option: &str) -> Option<String> {
    if field.name != SOUND_KIND_FIELD {
        return None;
    }
    let stem = moon_core::util::sound::sound_stem(option);
    if stem.is_empty() || stem.eq_ignore_ascii_case(SOUND_NONE) {
        return None;
    }
    if crate::media::sound::absent_after_scan(option) {
        Some(rust_i18n::t!("sounds.missing_mark").to_string())
    } else {
        None
    }
}

/// Whether a picklist row IS the stored value. Exact for a core-supplied list; for the sound
/// field, by stem — `BABYTOY`, `babytoy` and `BABYTOY.wav` are one sound, in the spellings
/// Moonbot itself stores. Folder prefixes are ignored; an empty tail matches no row.
pub(super) fn picklist_row_is(f: &SchemaField, row: &str, value: &str) -> bool {
    if f.name != SOUND_KIND_FIELD {
        return row == value;
    }
    let stem = moon_core::util::sound::sound_stem(value);
    !stem.is_empty() && moon_core::util::sound::sound_stem(row) == stem
}

/// Whether the text a field currently shows is one the core would refuse to store.
///
/// `moon_strategy_ops::fields::fv_from_str` leaves a field untouched when its text is not a value
/// of that field's type — a decimal comma is accepted, but a stray letter, an out-of-range number
/// or a fraction in an integer field are not. Without this marker the edit would look applied,
/// quietly do nothing, and the old value would come back with no explanation, which is the same
/// confusion the silent zero used to cause (it sent a number the user never typed instead).
///
/// Only free text can hold something the sender refuses: a checkbox has two states, a picklist
/// hands back its own entry, and a colour is the `AARRGGBB` text the picker produced. The caller
/// excludes the empty control a MIXED selection renders, which is not a draft at all.
pub(super) fn draft_rejected(f: &SchemaField, value: &str) -> bool {
    field_control(f) == FieldControl::FreeText
        && !moon_core::feed::field_text_is_valid(&f.type_name, value)
}

/// The schema field behind a named strategy field of one KIND.
///
/// Takes the kind rather than the strategy so a caller judging many drafts at once resolves each
/// strategy's kind once (see `sendable_field_edits`) instead of scanning the core's strategy list
/// per draft. The comparison is case-sensitive because a draft is keyed by the exact `name` its
/// schema field carries.
pub(super) fn schema_field_in_kind<'a>(
    store: &'a CoreStore,
    core: CoreId,
    ord: u8,
    name: &str,
) -> Option<&'a SchemaField> {
    kind_sections(store, core, ord)?
        .iter()
        .flat_map(|s| &s.fields)
        .find(|f| f.name == name)
}

/// Kind ordinals for the given strategies, resolved with ONE pass over each core's list.
///
/// `row` is a linear find, and a folder-wide edit stages one draft per selected strategy, so the
/// obvious per-draft lookup would cost O(drafts × strategies) on a panel that repaints on hover.
pub(super) fn kind_ordinals(
    store: &CoreStore,
    keys: impl Iterator<Item = Key>,
) -> HashMap<Key, u8> {
    let mut wanted: HashMap<CoreId, HashSet<u64>> = HashMap::new();
    for (core, id) in keys {
        wanted.entry(core).or_default().insert(id);
    }
    let mut out = HashMap::new();
    for (core, ids) in wanted {
        let Some(cd) = store.core(core) else { continue };
        for r in &cd.strategies {
            if ids.contains(&r.id) {
                // First match wins, as `row` resolves it, so a core listing an id twice cannot
                // make these two disagree about the kind.
                out.entry((core, r.id)).or_insert(r.kind_ordinal);
            }
        }
    }
    out
}

pub(super) fn is_on(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "1" | "on")
}

/// Choose the memo editor from field metadata alone, so typing never replaces the input.
/// Ordinary strings remain single-line even when a stored value contains newlines.
pub(super) fn is_memo_field(f: &SchemaField) -> bool {
    // Memo and multiline formula editors apply only to string fields. Numeric fields such as Int,
    // Double, and Single always use a single-line input even when their name contains `ema` (for
    // example, `trailingEma`); otherwise an ordinary numeric field expands like a formula editor.
    if f.type_name != "String" {
        return false;
    }
    is_formula_field(&f.name)
}

pub(super) fn is_formula_field(field: &str) -> bool {
    let name = field.to_ascii_lowercase();
    name.contains("custom")
        || name.contains("formula")
        || name.contains("ema")
        || name.contains("condition")
        || name.contains("filter")
}

pub(super) fn formula_snippets() -> [(&'static str, &'static str, &'static str); 10] {
    [
        ("EMA(t,i)", "token EMA", "EMA(60s, 1)"),
        ("BTC(t,i)", "BTC market EMA", "BTC(60s, 1)"),
        ("MIN(t,i)", "min price change", "MIN(15m, 1)"),
        ("MAX(t,i)", "max price change", "MAX(15m, 1)"),
        ("MAvg(t,i)", "avg of all EMAs", "MAvg(5m, 1)"),
        ("Avg(t,i)", "price average", "Avg(5m, 1)"),
        ("Vol(t,i)", "volume indicator", "Vol(5m, 1)"),
        ("Arb(ex)", "arb spread", "Arb(GateS)"),
        ("EMA short", "EMA(60s,1)<{v}", "EMA(60s, 1) < "),
        (
            "Multi-TF",
            "MIN(15m,1)<{v} AND MIN(5m,1)<{v}",
            "MIN(15m, 1) <  AND MIN(5m, 1) < ",
        ),
    ]
}

pub(super) fn field_id(field: &str) -> String {
    field
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Keep edit targets in their original order, but name the selection independently of it.
pub(super) fn editor_selection_id(keys: &[Key]) -> String {
    let part = |(core, id): &Key| format!("{core}-{id}");
    if let [key] = keys {
        return part(key);
    }
    let mut parts: Vec<_> = keys.iter().map(part).collect();
    parts.sort();
    parts.join(",")
}

pub(super) fn editor_state_id(selection_id: &str, field: &str) -> String {
    format!("{}:{selection_id}", field_id(field))
}

pub(super) fn append_snippet(current: &str, snippet: &str) -> String {
    if current.trim().is_empty() {
        snippet.to_string()
    } else if current.ends_with(' ') || current.ends_with('\n') {
        format!("{current}{snippet}")
    } else {
        format!("{current} {snippet}")
    }
}

/// Toggle a key's membership in a set, such as an expanded/collapsed state set.
pub(super) fn toggle<T: std::cmp::Eq + std::hash::Hash>(set: &mut HashSet<T>, key: T) {
    if !set.remove(&key) {
        set.insert(key);
    }
}

/// Folder-tree node containing named child folders and strategies directly in this folder.
///
/// Children are kept in INSERTION order, not sorted by name. The strategy list a core sends is an
/// ordered list the operator arranges in MoonBot, and moonproto synchronizes that order as the row
/// sequence of a Full snapshot (`docs/strats.md`, "Strategy Order"), with one folder's strategies
/// forming a contiguous group. So the order a folder first appears in that sequence IS its place in
/// the core's own tree, and the previous `BTreeMap` threw it away for a byte-wise alphabet that
/// matched neither MoonBot nor anything the operator arranged — `Zeta` above `alpha`, Cyrillic
/// names after every Latin one.
///
/// Folders holding no strategy have no place in that sequence; [`ensure_folder`] appends them, so
/// its caller decides their order among themselves.
#[derive(Default)]
pub(super) struct FolderNode<'a> {
    /// Child folders, in the order this level first saw each of them.
    children: Vec<(String, FolderNode<'a>)>,
    pub(super) strategies: Vec<&'a StrategyRow>,
}

impl<'a> FolderNode<'a> {
    /// Child folders paired with their names, in display order.
    pub(super) fn children(&self) -> impl Iterator<Item = (&str, &FolderNode<'a>)> {
        self.children
            .iter()
            .map(|(name, node)| (name.as_str(), node))
    }

    /// Borrow one child folder by name, appending it when this level has not seen it yet.
    ///
    /// Scanned from the END because the core groups one folder's strategies contiguously: for a
    /// run of rows sharing a path the match is the last child every time, which keeps the walk
    /// linear in practice instead of quadratic in the sibling count.
    ///
    /// Args:
    ///     name: One path segment, exactly as the data spells it.
    ///
    /// Returns:
    ///     The existing child of that name, or a fresh empty one appended after every sibling.
    fn child_mut(&mut self, name: &str) -> &mut FolderNode<'a> {
        match self.children.iter().rposition(|(seen, _)| seen == name) {
            Some(at) => &mut self.children[at].1,
            None => {
                self.children
                    .push((name.to_string(), FolderNode::default()));
                let appended = self.children.len() - 1;
                &mut self.children[appended].1
            }
        }
    }
}

/// Build a nested tree from strategy paths, split through [`path_segments`].
///
/// The iterator must arrive in the core's own strategy order — that sequence is what decides where
/// each folder sits. See [`FolderNode`].
pub(super) fn build_node<'a>(it: impl Iterator<Item = &'a StrategyRow>) -> FolderNode<'a> {
    let mut root = FolderNode::default();
    for r in it {
        let mut node = &mut root;
        for part in path_segments(&r.folder_path) {
            node = node.child_mut(&part);
        }
        node.strategies.push(r);
    }
    root
}

/// Ensure that a path exists for empty folders that contain no strategies yet.
///
/// A missing level is APPENDED after everything the strategy walk already placed, so the caller's
/// own order over these paths is the order they appear in — feed them in a deterministic one or the
/// tree reshuffles between frames.
pub(super) fn ensure_folder(root: &mut FolderNode, parts: &[String]) {
    let mut node = root;
    for part in parts {
        node = node.child_mut(part);
    }
}

/// Active and total strategy counts for every folder prefix of one core.
///
/// The accumulator keeps tree construction linear in the number of strategies: each strategy
/// contributes once to every prefix of its path, including the folder that directly contains it.
///
/// The key is the slash-joined prefix — the same string [`super::tree::moon`] uses for folder ids
/// and for the `expanded_folders` set — so these counts inherit the tree's own path aliasing and
/// introduce none of their own.
#[derive(Default)]
pub(super) struct FolderCounts {
    by_path: HashMap<String, FolderStat>,
    /// The same prefixes lowercased, for the question the CORE asks: it keys folders
    /// case-insensitively, so a tree spelling `Research` against strategies spelling `research`
    /// names one folder, and a case-sensitive answer would draw the second one as empty beside it.
    /// Bounded by the folder count rather than the row count — one entry per prefix, on first
    /// visit.
    folded: HashSet<String>,
    root: (usize, usize),
    /// Set for a core whose folders are not built, so no per-folder entry is worth allocating.
    totals_only: bool,
}

/// What one folder prefix accumulates: its caption's numbers, and its place in the core's order.
struct FolderStat {
    /// Checked strategies at or below this folder, after the caption's own filter.
    active: usize,
    /// All strategies at or below it, after that same filter.
    total: usize,
    /// Index of the FIRST strategy of this folder in the core's own list, filtered by nothing.
    ///
    /// The tree orders folders by this rather than by where their first VISIBLE row sits, and the
    /// difference is not cosmetic: with a filter on, a folder whose early rows are hidden would
    /// otherwise slide below a folder that starts later, so typing in the search box would
    /// rearrange the tree around the reader. Recorded on the first visit to each prefix, which is
    /// the earliest by construction — the walk goes through the list in order.
    first_seen: usize,
}

impl FolderCounts {
    /// Counts only the core total, for a collapsed core whose folder rows are never built.
    /// [`Self::for_path`] reports nothing in this mode and must not be consulted.
    pub(super) fn totals_only() -> Self {
        Self {
            totals_only: true,
            ..Self::default()
        }
    }

    /// Adds one strategy to its own folder and to every ancestor folder.
    ///
    /// The filter gate lives here rather than at the call site so a caller cannot accidentally
    /// count rows the captions must exclude. Only kind and direction gate a count; search text and
    /// active-only visibility hide rows from the tree without changing any folder's `active/total`.
    ///
    /// Args:
    ///     row: Strategy contributing to its folder chain when it passes the count predicate.
    ///     filter: Prepared kind/direction count predicate.
    ///     at: Index of this strategy in the core's own list, for [`FolderStat::first_seen`].
    ///
    /// Returns:
    ///     Nothing; matching counters are updated in place.
    pub(super) fn add(&mut self, row: &StrategyRow, filter: &PreparedFilter, at: usize) {
        // The walk itself is NOT gated: a folder's place in the tree comes from the core's list as
        // it stands, not from the rows a filter happens to leave. Only the numbers are gated.
        // `(checked, counted)` as numbers, once: the three sites below add exactly these two.
        let (hit, one) = match filter.counts(row) {
            true => (usize::from(row.active == Some(true)), 1),
            false => (0, 0),
        };
        self.root.0 += hit;
        self.root.1 += one;
        if self.totals_only {
            return;
        }
        for key in path_prefixes(&row.folder_path) {
            // Look up before inserting so a repeat visit to a known folder does not clone the key.
            if let Some(e) = self.by_path.get_mut(&key) {
                e.active += hit;
                e.total += one;
            } else {
                self.folded.insert(key.to_lowercase());
                self.by_path.insert(
                    key.clone(),
                    FolderStat {
                        active: hit,
                        total: one,
                        first_seen: at,
                    },
                );
            }
        }
    }

    /// Returns `(active, total)` at or below a folder, or `(0, 0)` for a folder holding no
    /// strategies — the case of a UI-only folder created before its first strategy.
    pub(super) fn for_path(&self, path: &str) -> (usize, usize) {
        self.by_path
            .get(path)
            .map_or((0, 0), |stat| (stat.active, stat.total))
    }

    /// Whether any strategy of this core lives at or below a folder path.
    ///
    /// The accumulator walks every row's whole prefix chain regardless of the filter, so this
    /// answers about the CORE's folders rather than about the rows currently drawn — which is what
    /// a caller deciding "is this folder empty" has to ask. Case-insensitively, because that is how
    /// the core decides whether two spellings name one folder.
    pub(super) fn knows(&self, path: &str) -> bool {
        self.folded.contains(&path.to_lowercase())
    }

    /// Where a folder sits in the core's own order, or `None` for one holding no strategy at all.
    ///
    /// `None` is the empty folder — it appears in no strategy's path, so the core's list says
    /// nothing about where it belongs, and the tree appends those instead.
    pub(super) fn order_of(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).map(|stat| stat.first_seen)
    }

    /// Returns `(active, total)` over every counted strategy, which is the core's own caption.
    pub(super) fn root(&self) -> (usize, usize) {
        self.root
    }
}

/// Displayed checkbox totals for the core root and every folder prefix.
///
/// One strategy contributes to each of its prefixes, so a complete tree build no longer rescans
/// the core for every folder. Empty coverage and mixed coverage both display unchecked.
#[derive(Default)]
pub(super) struct FolderChecks {
    by_path: HashMap<String, (usize, usize)>,
    root: (usize, usize),
}

impl FolderChecks {
    /// Add one row to the root and its folder chain using the displayed staged/server value.
    pub(super) fn add(
        &mut self,
        row: &StrategyRow,
        filter: &PreparedFilter,
        staged: &HashMap<Key, bool>,
        core: CoreId,
    ) {
        if !filter.matches(row) {
            return;
        }
        let checked = staged.get(&(core, row.id)).copied().unwrap_or(row.checked);
        let increment = |(total, unchecked): &mut (usize, usize)| {
            *total += 1;
            *unchecked += usize::from(!checked);
        };
        increment(&mut self.root);
        for key in path_prefixes(&row.folder_path) {
            increment(self.by_path.entry(key).or_default());
        }
    }

    /// Return whether the folder has visible coverage and every displayed child is checked.
    pub(super) fn for_path(&self, path: &str) -> bool {
        self.by_path
            .get(path)
            .is_some_and(|&(total, unchecked)| total > 0 && unchecked == 0)
    }

    /// Return whether the core root has visible coverage and every displayed row is checked.
    pub(super) fn root(&self) -> bool {
        let (total, unchecked) = self.root;
        total > 0 && unchecked == 0
    }
}

/// Collect the strategies one core or folder row's bulk checkbox covers.
///
/// Coverage is the whole subtree that PASSES THE FILTER, which is not the same set as the rows on
/// screen: a collapsed core or folder draws none of its descendants and still covers all of them,
/// exactly as its caption already counts them. What the filter removes is genuinely excluded, so a
/// search or an active-only view narrows one click to the matching rows. That also differs from
/// [`FolderCounts`], whose caption ignores search and active-only — the caption describes the
/// folder, this describes one click.
///
/// Display and click both use this set, so changing the filter between two clicks deliberately
/// changes what the second one acts on and what the box shows.
///
/// Args:
///     rows: Live strategy rows of one core.
///     path: Folder segments, empty for the core root.
///     filter: Prepared row predicate shared with the current tree build.
///
/// Returns:
///     `(id, server checked flag)` for every covered strategy at or below `path`.
pub(super) fn subtree_check_targets(
    rows: &[StrategyRow],
    path: &[String],
    filter: &PreparedFilter,
) -> Vec<(u64, bool)> {
    // Through `ops` rather than a private path test of its own: that module owns segment splitting
    // for the whole window, and a second copy here would be a second place for `"test"` to start
    // swallowing `"testing"`. Filtering before the map keeps one pass and one allocation for a
    // click that can cover a whole account.
    rows.iter()
        .filter(|row| path_starts_with(&row.folder_path, path) && filter.matches(row))
        .map(|row| (row.id, row.checked))
        .collect()
}

/// Whether a core or folder bulk checkbox should display as checked.
///
/// The box is a summary of the strategies [`subtree_check_targets`] returns: on only when that
/// set is non-empty and every member's displayed checkbox is on. Displayed means the staged
/// overlay when one exists, otherwise the core's acknowledged flag — the same `val` a strategy
/// row paints, not the running-dot. Empty coverage (an empty folder, or a filter that hid every
/// child) is unchecked. Partial coverage is also unchecked; there is no mixed mark.
///
/// Args:
///     targets: `(id, server checked flag)` from [`subtree_check_targets`].
///     staged: Retained per-strategy overlay keyed by `(core, id)`.
///     core: Core owning the row, used to look up staging.
///
/// Returns:
///     `true` when every covered strategy currently shows checked.
pub(super) fn subtree_displayed_all_checked(
    targets: &[(u64, bool)],
    staged: &HashMap<Key, bool>,
    core: CoreId,
) -> bool {
    !targets.is_empty()
        && targets
            .iter()
            .all(|(id, server)| staged.get(&(core, *id)).copied().unwrap_or(*server))
}

/// Collect the folder rows a bulk click used to carry when folder boxes were independent.
///
/// Kept under `cfg(test)` for the coverage tests that still pin this membership; production
/// display now derives each folder box from descendant strategies, so the click no longer copies
/// nested folder bits.
///
/// Args:
///     rows: Live strategy rows of one core.
///     path: Folder segments the click landed on, empty for the core root.
///     filter: Prepared row predicate shared with the current tree build.
///
/// Returns:
///     Slash-joined paths of every folder strictly below `path`, each listed once.
#[cfg(test)]
pub(super) fn subtree_folder_paths(
    rows: &[StrategyRow],
    path: &[String],
    filter: &PreparedFilter,
) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for row in rows {
        if !path_starts_with(&row.folder_path, path) || !filter.matches(row) {
            continue;
        }
        // Every ancestor below the clicked path, so an intermediate folder is carried even when no
        // strategy sits directly in it.
        out.extend(path_prefixes(&row.folder_path).into_iter().skip(path.len()));
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests;

/// Return the keys the current filter hides, for pruning a selection to what the tree shows.
///
/// Visibility is judged by the filter alone, never by `flat_order`, so collapsing a folder can
/// never shrink the selection. A key is hidden when its core fails the exchange filter, when its
/// live row fails the row filter, or, with no live row, when it is listed in the core's Deleted
/// folder under a name the search rejects. Any other absent key is kept: unknown is not hidden.
///
/// Args:
///     keys: Candidate keys, typically the selection set plus the primary.
///     store: Live store supplying each key's row.
///     filter: Current tree filter.
///     venues: Each core's reported venue, as the tree build reads it.
///     deleted: Each core's Deleted-folder rows, as the tree build reads them.
///
/// Returns:
///     The subset of `keys` the filter hides.
pub(super) fn filter_hidden_keys(
    keys: impl IntoIterator<Item = Key>,
    store: &CoreStore,
    filter: &super::filter::StrategyFilter,
    venues: &HashMap<CoreId, CoreVenue>,
    deleted: &HashMap<CoreId, Vec<HeadRow>>,
) -> HashSet<Key> {
    let prepared = filter.prepare();
    keys.into_iter()
        .filter(|&(core, id)| {
            if !filter.core_matches(venues.get(&core)) {
                return true;
            }
            if let Some(r) = row(store, core, id) {
                return !prepared.matches(r);
            }
            deleted
                .get(&core)
                .and_then(|rows| rows.iter().find(|h| h.strategy_id as u64 == id))
                .is_some_and(|h| !prepared.name_matches(&h.name))
        })
        .collect()
}
