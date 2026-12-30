//! Table persistence helpers for `layout.toml`.
//!
//! After choosing a stable persistence ID, a table restores widths when it creates state:
//! `state.column_widths = table_persist::saved(backend, &id);`
//! Dockable blocks install the state observer through `TableBinding::observe_writes` so
//! a preview never persists widths or column order. Context-sensitive panels derive
//! `id` with [`ctx_id`]. The base portion
//! normally matches the ID passed to `MoonDataTable::new`, while the `:dock`/`:win` suffix keeps
//! layouts separate.
//!
//! Widths live in `layout.table_column_widths`. Dragged column order lives in
//! `layout.table_column_order` under the same id, through [`saved_order`] and [`persist_order`].
//! Mutations set `layout_dirty`, and the shared debounced/quit save path writes the whole layout,
//! so both maps are flushed by the 100 ms coordination drain and by `on_app_quit`. Visible-column
//! sets use the parallel [`visible`] and [`set_visible`] helpers; user-selected sorts use
//! [`saved_sort`] and [`set_sort`]. Docked Orders and Alerts keep their group order in
//! `docks.json`. Only their detached windows keep it here. Supporting another
//! table's columns, order, or sort requires no table-specific storage code here.
//!
//! The module also owns the SIBLING per-context preferences of those tables — [`report_filters`]
//! and [`set_report_filters`], [`core_status_mode`] and [`set_core_status_mode`] — because they are
//! keyed by the same [`ctx_id`] and written under the same compare-then-mark-dirty contract. That
//! last pair is not a table preference at all; it is here because it is keyed and written exactly
//! like one. Keeping every writer of that contract in one file is the point; a panel that reaches
//! into `layout` directly is the drift this prevents.

use crate::panels::instance::PanelSubscription as _;
use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, App, Entity, IntoElement, SharedString};
use moon_core::config::{ReportFilterPrefs, TableSortPreference};
use moon_ui::{MoonButton, MoonDataTableState};

use crate::Backend;
use crate::panels::instance::BlockCx;
use moon_core::config::presets::ids::{BlockKind, is_copy, kind_of};
use moon_core::config::presets::sections::blocks::{
    BlockEntry, BlockSettings, ReportBlock, TableBlock, TableCores,
};
use moon_core::config::presets::sections::columns::TableColumns;
use std::cell::RefCell;

/// Preset visibility is shared, but drag order is independent in each docked report.
pub(crate) fn report_order_id(group: &str) -> String {
    format!("report-table-v2:{group}:dock")
}

/// Fall back to the old order without migrating widths, sort or filters.
pub(crate) fn report_order(layout: &moon_core::config::WindowLayout, group: &str) -> Vec<String> {
    layout
        .table_column_order
        .get(&report_order_id(group))
        .or_else(|| {
            layout
                .table_column_order
                .get(&ctx_id("report-table-v2", false))
        })
        .cloned()
        .unwrap_or_default()
}

/// Wake docked tables after shared visibility or group order changes.
pub(crate) struct PresetColumns {
    pub group: String,
    pub orders: Vec<String>,
    pub report: bool,
    pub orders_visibility: bool,
    pub report_visibility: bool,
}

impl gpui::EventEmitter<PresetColumns> for Backend {}

/// A manual visibility change affects only followers of this shared dock context.
struct DockVisibility(String);

impl gpui::EventEmitter<DockVisibility> for Backend {}

/// Returns a context-qualified storage ID for a table and its sibling preferences.
///
/// A docked tab uses `base:dock`; a detached or separately opened window uses `base:win`.
/// Separate keys let a narrow tab and a wide window retain different layouts and related choices.
pub fn ctx_id(base: &str, detached: bool) -> String {
    format!("{base}:{}", if detached { "win" } else { "dock" })
}

/// Recover the table id shared by every context of one [`ctx_id`].
///
/// The inverse of the function above, kept beside it so a caller holding one context id can reach
/// its siblings without re-spelling the base literal or re-deriving the separator.
///
/// Args:
///     ctx_id: Any context-qualified table id.
///
/// Returns:
///     Everything before the final colon, or `None` when the input has no colon. The context
///     suffix is intentionally not validated so callers can migrate all sibling contexts.
pub fn base_of(ctx_id: &str) -> Option<&str> {
    ctx_id.rsplit_once(':').map(|(base, _)| base)
}

/// Builds a toolbar button that resets every column width in `state` to automatic fill.
///
/// This is the button equivalent of Shift+double-clicking a divider. `id` must uniquely identify
/// the button element. Persistence occurs when the state observer subsequently calls [`persist`].
pub fn reset_button(id: impl Into<SharedString>, state: &Entity<MoonDataTableState>) -> AnyElement {
    let state = state.clone();
    MoonButton::new(Into::<SharedString>::into(id))
        .ghost()
        .label("⤢")
        .tooltip(rust_i18n::t!("tables.reset_widths").to_string())
        .on_click(move |_, _window, app| reset(&state, app))
        .render()
        .into_any_element()
}

/// Returns stored column widths for `id` to seed `MoonDataTableState::column_widths`.
///
/// Returns an empty map when the layout contains no entry, including after a full reset.
pub fn saved(backend: &Backend, id: &str) -> HashMap<String, f32> {
    backend
        .layout
        .table_column_widths
        .get(id)
        .cloned()
        .unwrap_or_default()
}

/// Resets all table column widths to automatic fill.
///
/// Clears `column_widths` in state and notifies observers. A panel observer then removes the
/// layout entry through [`persist`]. Does nothing, including no notification, when already empty.
pub fn reset(state: &Entity<MoonDataTableState>, cx: &mut App) {
    state.update(cx, |s, c| {
        if !s.column_widths.is_empty() {
            s.column_widths.clear();
            c.notify();
        }
    });
}

/// Append columns added after field sets were saved to every saved set of one table.
///
/// A saved visible set is an EXPLICIT list, so a column added later is simply absent from it and
/// would stay hidden for everyone who ever arranged their fields, while a new display feature
/// ships ON. An empty set is not a user choice — the panels never write one — so it is left alone.
/// Each table runs this once, behind its own completion marker in the window layout.
///
/// Args:
///     sets: Every table's saved visible-column set, keyed by context id.
///     prefix: Context-id prefix selecting the one table to migrate (`"<base>:"`).
///     added: Keys of the columns to append when absent.
pub fn append_added_columns(sets: &mut HashMap<String, Vec<String>>, prefix: &str, added: &[&str]) {
    for (id, keys) in sets.iter_mut() {
        if !id.starts_with(prefix) || keys.is_empty() {
            continue;
        }
        for column in added {
            if !keys.iter().any(|key| key == column) {
                keys.push((*column).to_string());
            }
        }
    }
}

/// Returns the stored SET of visible-column keys for `id` in canonical order.
///
/// Panels use it while being created or detached. `None` means there is no stored entry, so the
/// table keeps its default, usually all columns visible. Pass the same context-qualified ID used
/// for widths so docked (`:dock`) and windowed (`:win`) field sets remain separate.
pub fn visible(backend: &Backend, id: &str) -> Option<Vec<String>> {
    backend.layout.table_visible_columns.get(id).cloned()
}

/// Stores the SET of visible-column keys for `id` in canonical order.
///
/// Callers invoke this after a visibility toggle. Updates the in-memory layout and marks
/// `layout_dirty` only when the list differs. This function does not reject an empty list; callers
/// must keep at least one column visible to avoid persisting an unusable empty table.
/// Manual dock edits wake followers without publishing a group column order.
pub fn set_visible(backend: &Entity<Backend>, id: &str, keys: Vec<String>, cx: &mut App) {
    backend.update(cx, |b, cx| {
        if b.layout.table_visible_columns.get(id) != Some(&keys) {
            b.layout.table_visible_columns.insert(id.to_string(), keys);
            b.layout_dirty = true;
            if id.ends_with(":dock") {
                cx.emit(DockVisibility(id.to_owned()));
            }
        }
    });
}

/// Return the stored sort preference for a context-qualified table id.
///
/// Panels validate the returned column key against their current descriptors before applying it.
/// `None` means the table must retain its historical default.
pub fn saved_sort(backend: &Backend, id: &str) -> Option<TableSortPreference> {
    backend.layout.table_sorts.get(id).cloned()
}

/// Store or clear one table's sort preference under the compare-then-mark-dirty contract.
///
/// Passing `None` removes the entry so panels can represent their historical default without an
/// unnecessary serialized value. Repeating the current value performs no write and does not arm
/// the layout saver.
pub fn set_sort(
    backend: &Entity<Backend>,
    id: &str,
    preference: Option<TableSortPreference>,
    cx: &mut App,
) {
    backend.update(cx, |b, _| {
        if update_sort_preferences(&mut b.layout.table_sorts, id, preference) {
            b.layout_dirty = true;
        }
    });
}

/// Apply one optional sort value to the shared map and report whether it changed.
///
/// Kept pure so insert, direction change, no-op, and reset semantics have a direct regression test
/// without constructing a GPUI application context.
fn update_sort_preferences(
    preferences: &mut HashMap<String, TableSortPreference>,
    id: &str,
    next: Option<TableSortPreference>,
) -> bool {
    match next {
        Some(next) if preferences.get(id) != Some(&next) => {
            preferences.insert(id.to_string(), next);
            true
        }
        Some(_) => false,
        None => preferences.remove(id).is_some(),
    }
}

/// Returns the stored Report toolbar filters for `id`, borrowed from the live layout.
///
/// `None` means nothing was ever stored for that host context, which leaves the panel's own
/// defaults standing. Pass the same context-qualified id used for widths.
pub fn report_filters<'a>(backend: &'a Backend, id: &str) -> Option<&'a ReportFilterPrefs> {
    backend.layout.report_filters.get(id)
}

/// Stores the Report toolbar filters for `id` when they differ from what is already there.
///
/// The same compare-then-mark-dirty rule as [`set_visible`]: an unchanged set writes nothing and
/// leaves `layout_dirty` alone, so a no-op toolbar click cannot schedule a layout flush.
pub fn set_report_filters(
    backend: &Entity<Backend>,
    id: &str,
    prefs: ReportFilterPrefs,
    cx: &mut App,
) {
    backend.update(cx, |b, _| {
        if b.layout.report_filters.get(id) != Some(&prefs) {
            b.layout.report_filters.insert(id.to_string(), prefs);
            b.layout_dirty = true;
        }
    });
}

/// Returns the stored Core Status presentation code for `id`, borrowed from the live layout.
///
/// The code is OPAQUE here: this module never spells the panel's vocabulary, so a value written by
/// a newer build, or by hand, comes back verbatim. `None` means nothing was ever stored for that
/// context. The caller resolves the code and must fall back to its own default on anything it does
/// not recognise. Pass the same context-qualified id used for widths.
///
/// Args:
///     backend: Live backend whose layout holds the persisted code.
///     id: Context-qualified Core Status mode key.
///
/// Returns:
///     The stored opaque code, or `None` when that context has no entry.
pub fn core_status_mode<'a>(backend: &'a Backend, id: &str) -> Option<&'a str> {
    backend.layout.core_status_mode.get(id).map(String::as_str)
}

/// Stores the Core Status presentation code for `id` when it differs from what is already there.
///
/// The same compare-then-mark-dirty rule as [`set_visible`]: re-selecting the mode already stored
/// writes nothing and leaves `layout_dirty` alone, so a repeated click cannot arm a layout flush.
///
/// Args:
///     backend: Shared backend whose layout receives a changed code.
///     id: Context-qualified Core Status mode key.
///     code: Opaque stable code owned by the Core Status panel.
///     cx: GPUI application context for the backend update.
///
/// Returns:
///     Nothing; only a changed code marks the layout dirty.
pub fn set_core_status_mode(backend: &Entity<Backend>, id: &str, code: &str, cx: &mut App) {
    backend.update(cx, |b, _| {
        if update_core_status_mode(&mut b.layout.core_status_mode, id, code) {
            b.layout_dirty = true;
        }
    });
}

/// Apply one presentation code to the shared map and report whether it changed.
///
/// Kept pure for the same reason as [`update_sort_preferences`]: insert, switch and no-op then have
/// a direct regression test without constructing a GPUI application context.
///
/// Args:
///     modes: Shared per-context map to update.
///     id: Context-qualified Core Status mode key.
///     code: Opaque stable code to store for the context.
///
/// Returns:
///     `true` when the map changed, otherwise `false`.
fn update_core_status_mode(modes: &mut HashMap<String, String>, id: &str, code: &str) -> bool {
    if modes.get(id).map(String::as_str) == Some(code) {
        return false;
    }
    modes.insert(id.to_string(), code.to_string());
    true
}

/// Stores the table's current column widths for `id` when they change.
///
/// Intended for a render/change observer: it only compares maps unless an update is needed.
/// A changed non-empty map replaces the in-memory layout entry and marks `layout_dirty`. An empty
/// map removes an existing entry and marks it dirty, preserving a full reset so the next panel
/// instance opens with automatic widths. If both current state and layout entry are empty, this is
/// a no-op.
pub fn persist(
    backend: &Entity<Backend>,
    id: &str,
    state: &Entity<MoonDataTableState>,
    cx: &mut App,
) {
    let cur = state.read(cx).column_widths.clone();
    backend.update(cx, |b, _| {
        let existing = b.layout.table_column_widths.get(id);
        if cur.is_empty() {
            if existing.is_some() {
                b.layout.table_column_widths.remove(id);
                b.layout_dirty = true;
            }
        } else if existing != Some(&cur) {
            b.layout.table_column_widths.insert(id.to_string(), cur);
            b.layout_dirty = true;
        }
    });
}

/// Returns the stored dragged column order for `id`.
///
/// An empty vec means the table has no saved order and must keep its source order. Pass the same
/// context-qualified id used for widths so a docked tab and a detached window stay separate.
///
/// Args:
///     backend: Live backend whose layout holds the order.
///     id: Context-qualified table id.
///
/// Returns:
///     The stored column ids, or an empty vec when that context has no entry.
pub fn saved_order(backend: &Backend, id: &str) -> Vec<String> {
    backend
        .layout
        .table_column_order
        .get(id)
        .cloned()
        .unwrap_or_default()
}

/// Drop unknown column ids and append ids the table has gained.
///
/// Walks `stored` first, skipping blanks, duplicates, and ids absent from `live`, then appends
/// every remaining `live` id in source order. An empty `stored` stays empty so a table the user
/// never reordered keeps its source order, including a later change to that source order. An empty
/// `live` returns `stored` unchanged: the caller does not know the columns yet and must not treat
/// every saved id as removed.
///
/// Args:
///     stored: Column ids last written for this table, in dragged order.
///     live: Column ids the table can show now, in source order.
///
/// Returns:
///     The order to seed into `MoonDataTableState::column_order`.
pub fn merge_column_order(stored: &[String], live: &[&str]) -> Vec<String> {
    if stored.is_empty() || live.is_empty() {
        return stored.to_vec();
    }
    let live_set: HashSet<&str> = live.iter().copied().collect();
    let mut seen = HashSet::<String>::new();
    let mut merged = Vec::new();
    for key in stored {
        if key.is_empty() || !live_set.contains(key.as_str()) {
            continue;
        }
        if seen.insert(key.clone()) {
            merged.push(key.clone());
        }
    }
    for key in live {
        if seen.insert((*key).to_string()) {
            merged.push((*key).to_string());
        }
    }
    merged
}

/// Column ids to seed into a new table state for `id`.
///
/// Args:
///     backend: Live backend whose layout holds the order.
///     id: Context-qualified table id.
///     live: Current column ids in source order. Empty means the schema is not loaded yet.
///
/// Returns:
///     Shared ids for `MoonDataTableState::column_order`. Empty leaves the table on source order.
pub fn restored_order(backend: &Backend, id: &str, live: &[&str]) -> Vec<SharedString> {
    merge_column_order(&saved_order(backend, id), live)
        .into_iter()
        .map(SharedString::from)
        .collect()
}

/// Stores `state.column_order` for `id` when this table's own order changed.
///
/// `seen` is the order this table instance last observed, seeded with whatever was restored.
/// The state observer also fires for a resize, a sort, or a selection. Two open tables can
/// share one context id, and writing on those other notifications would replace the saved
/// order with the second table's unchanged list. An empty order that did move removes the
/// entry, so the next open uses source order. Repeating the current list does not arm the
/// layout saver.
///
/// Args:
///     backend: Shared backend whose layout receives a changed order.
///     id: Context-qualified table id.
///     state: Table state whose `column_order` is the user's sequence.
///     seen: This instance's last local order. Updated when `state` has moved.
///     cx: GPUI application context for the backend update.
///
/// Returns:
///     Nothing; only a changed list marks the layout dirty.
pub fn persist_order(
    backend: &Entity<Backend>,
    id: &str,
    state: &Entity<MoonDataTableState>,
    seen: &mut Vec<SharedString>,
    cx: &mut App,
) {
    let current = &state.read(cx).column_order;
    if !remember_column_order(seen, current) {
        return;
    }
    let stored: Vec<String> = current.iter().map(|key| key.to_string()).collect();
    set_order(backend, id, &stored, cx);
}

/// Write the order explicitly, including a reset when the visible column set changes.
pub(crate) fn set_order(backend: &Entity<Backend>, id: &str, order: &[String], cx: &mut App) {
    backend.update(cx, |b, _| {
        if update_column_order(&mut b.layout.table_column_order, id, order) {
            b.layout_dirty = true;
        }
    });
}

/// Reports whether `current` differs from the order this table last observed.
///
/// Equal means the notification was not a drag. Callers keep `seen` for the life of one table
/// instance and seed it with the restored order, so a sibling instance that shares the context
/// id cannot have its save replaced by a resize or a click here.
///
/// Args:
///     seen: Last order observed for this table instance. Replaced when `current` differs.
///     current: `MoonDataTableState::column_order` at this notification.
///
/// Returns:
///     `true` when `current` should be written. `seen` then holds `current`.
fn remember_column_order(seen: &mut Vec<SharedString>, current: &[SharedString]) -> bool {
    if seen.as_slice() == current {
        return false;
    }
    *seen = current.to_vec();
    true
}

/// Apply one column-order list to the shared map and report whether it changed.
///
/// Kept pure so insert, no-op, context isolation, and reset have a direct regression test without
/// constructing a GPUI application context. An empty list removes the entry.
///
/// Args:
///     orders: Shared per-context map to update.
///     id: Context-qualified table id.
///     next: Column ids in dragged order. Empty clears the entry.
///
/// Returns:
///     `true` when the map changed, otherwise `false`.
fn update_column_order(
    orders: &mut HashMap<String, Vec<String>>,
    id: &str,
    next: &[String],
) -> bool {
    if next.is_empty() {
        return orders.remove(id).is_some();
    }
    if orders.get(id).map(Vec::as_slice) == Some(next) {
        return false;
    }
    orders.insert(id.to_string(), next.to_vec());
    true
}

#[cfg(test)]
mod tests;

/// Only non-empty lists shadow a shared column preference.
pub(crate) fn column_ownership(entry: Option<&BlockEntry>) -> (bool, bool) {
    let table = match entry.and_then(|e| e.settings.as_ref()) {
        Some(BlockSettings::Table(t)) => t,
        Some(BlockSettings::Report(r)) => &r.table,
        _ => return (false, false),
    };
    table.columns.as_ref().map_or((false, false), |c| {
        (!c.order.is_empty(), !c.visible.is_empty())
    })
}

impl BlockCx {
    /// Global wallets and scoped trade popups have no dock key, even in an unnamed group.
    pub(crate) fn standalone() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            preview: None,
        }
    }

    /// Copies inherit unconfigured visibility and order from the original context.
    fn defaults_id<'a>(&self, id: &'a str) -> std::borrow::Cow<'a, str> {
        if is_copy(&self.name)
            && let Some(base) = base_of(id)
                .and_then(|key| key.strip_suffix(&self.name))
                .and_then(|key| key.strip_suffix(':'))
        {
            return ctx_id(base, id.ends_with(":win")).into();
        }
        id.into()
    }

    /// GPUI scopes descendant ids at the nearest named ancestor.
    pub(crate) fn element_id(&self, base: &'static str) -> SharedString {
        if is_copy(&self.name) {
            format!("{base}:{}", self.name).into()
        } else {
            base.into()
        }
    }

    /// Retained live panels follow a switch. Scene copies follow only their own snapshot.
    pub(crate) fn entry<'a>(&'a self, b: &'a Backend) -> Option<&'a BlockEntry> {
        if self.name.is_empty() {
            return None;
        }
        self.settings_source(b)
            .filter(|entry| entry.settings.is_some())
    }

    /// A preview owns all local edits so none can fall back to the legacy profile.
    pub(crate) fn writes_block(&self, b: &Backend) -> bool {
        self.is_preview() || is_copy(&self.name) || self.entry(b).is_some()
    }

    /// Report nests its common fields beside its own filters.
    pub(crate) fn table<'a>(&'a self, b: &'a Backend) -> Option<&'a TableBlock> {
        match self.entry(b)?.settings.as_ref()? {
            BlockSettings::Table(t) => Some(t),
            BlockSettings::Report(r) => Some(&r.table),
            _ => None,
        }
    }

    /// Order and visibility are independent overrides, even on a copy with its own picker.
    pub(crate) fn column_ownership(&self, b: &Backend) -> (bool, bool) {
        column_ownership(self.entry(b))
    }

    /// Missing settings leave legacy toolbars visible.
    pub(crate) fn filters_visible(&self, b: &Backend) -> bool {
        self.table(b).and_then(|t| t.filter_row).unwrap_or(true)
    }

    /// Orders and Alerts keep their dock columns until the first window preference is saved.
    pub(crate) fn visible(&self, b: &Backend, id: &str) -> Option<Vec<String>> {
        self.table(b)
            .and_then(|t| t.columns.as_ref())
            .map(|c| c.visible.clone())
            .filter(|v| !v.is_empty())
            .or_else(|| {
                let context = self.defaults_id(id);
                visible(b, &context).or_else(|| match context.as_ref() {
                    "orders-table:win" => visible(b, "orders-table:dock"),
                    "alerts-table:win" => visible(b, "alerts-table:dock"),
                    _ => None,
                })
            })
    }

    /// A portable order follows a panel across dock and detached contexts.
    pub(crate) fn order(&self, b: &Backend, live: &[&str]) -> Option<Vec<SharedString>> {
        let keys = &self.table(b)?.columns.as_ref()?.order;
        (!keys.is_empty()).then(|| {
            merge_column_order(keys, live)
                .into_iter()
                .map(Into::into)
                .collect()
        })
    }

    /// Restore the picker and seed the table without issuing a drag notification.
    pub(crate) fn restore_table(
        &self,
        backend: &Entity<Backend>,
        table: &Entity<MoonDataTableState>,
        selection: Option<&mut HashSet<u64>>,
        source: TableSource<'_>,
        cx: &mut App,
    ) -> (String, Vec<SharedString>) {
        let b = backend.read(cx);
        if let Some(selection) = selection {
            self.restore_selection(b, selection);
        }
        let id = self.table_id(source.base, source.detached);
        let fallback_id = self.defaults_id(&id);
        let order = self.order(b, source.keys).unwrap_or_else(|| {
            if !source.detached
                && let Some(dock) = source.dock_order
            {
                return dock.to_vec();
            }
            restored_order(b, &fallback_id, source.keys)
        });
        let widths = saved(b, &id);
        table.update(cx, |state, _| {
            state.column_widths = widths;
            state.column_order.clone_from(&order);
        });
        (id, order)
    }
}

/// A dock may own its order separately from the detached layout.
pub(crate) struct TableSource<'a> {
    pub base: &'static str,
    pub detached: bool,
    pub keys: &'a [&'a str],
    pub dock_order: Option<&'a [SharedString]>,
}

/// Remember only the settings this view has consumed. Header and label edits are independent.
pub(crate) struct TableBinding {
    block: BlockCx,
    shown: RefCell<(Option<BlockSettings>, Option<u64>)>,
}

impl std::ops::Deref for TableBinding {
    type Target = BlockCx;

    /// Reads always resolve against the current workspace.
    fn deref(&self) -> &BlockCx {
        &self.block
    }
}

impl TableBinding {
    /// Seed the comparison before the first backend notification can arrive.
    pub(crate) fn new(block: BlockCx, b: &Backend) -> Self {
        let shown = Self::snapshot(&block, b);
        Self {
            block,
            shown: RefCell::new(shown),
        }
    }

    /// A symbolic active pick also changes when the window changes core.
    fn active(block: &BlockCx, b: &Backend) -> Option<u64> {
        block
            .table(b)
            .filter(|t| t.cores == TableCores::Active)
            .and_then(|_| b.active_trade_core(&block.group))
    }

    /// Clone the portable fields only on a real load or edit.
    fn snapshot(block: &BlockCx, b: &Backend) -> (Option<BlockSettings>, Option<u64>) {
        (
            block.entry(b).and_then(|e| e.settings.clone()),
            Self::active(block, b),
        )
    }

    /// Dock dumps can run while the backend itself is leased.
    pub(crate) fn owns_display(&self) -> bool {
        self.shown.borrow().0.is_some()
    }

    /// A table never changes between a live instance and a scene copy. Install width and
    /// order persistence only for the lifetime of a live instance, including auxiliary tables.
    pub(crate) fn observe_writes(block: &BlockCx, register: impl FnOnce() -> gpui::Subscription) {
        if !block.is_preview() {
            register().detach();
        }
    }

    /// A feed wake or our own publication must not reset text inputs or rerun a query.
    pub(crate) fn observe_table<P: 'static>(
        &self,
        backend: &Entity<Backend>,
        cx: &mut gpui::Context<P>,
        identity: fn(&P) -> &TableBinding,
        reload: fn(&mut P, BlockCx, &mut gpui::Context<P>),
    ) {
        cx.observe(backend, move |panel, backend, cx| {
            let b = backend.read(cx);
            let binding = identity(panel);
            let current = binding.entry(b).and_then(|e| e.settings.as_ref());
            let changed = {
                let shown = binding.shown.borrow();
                shown.0.as_ref() != current || shown.1 != Self::active(binding, b)
            };
            if changed {
                let block = binding.block.clone();
                reload(panel, block, cx);
            }
        })
        .until_release(cx);
    }

    /// Resolve the current context on delivery, since a retained tab can detach or gain settings.
    pub(crate) fn observe_visibility<P: 'static>(
        backend: &Entity<Backend>,
        cx: &mut gpui::Context<P>,
        context: fn(&P) -> (&TableBinding, &str),
        apply: fn(&mut P, &mut gpui::Context<P>),
    ) {
        cx.subscribe(
            backend,
            move |panel, backend, event: &DockVisibility, cx| {
                let (block, id) = context(panel);
                if !block.is_preview()
                    && !block.column_ownership(backend.read(cx)).1
                    && block.defaults_id(id) == event.0
                {
                    apply(panel, cx);
                    cx.notify();
                }
            },
        )
        .until_release(cx);
    }

    /// Consume preview changes locally. A live edit snapshots before its backend notification.
    pub(crate) fn edit_settings(
        &self,
        backend: &Entity<Backend>,
        picker: Option<&HashSet<u64>>,
        cx: &mut App,
        edit: impl FnOnce(&mut BlockSettings),
    ) -> bool {
        if self.is_preview() {
            return true;
        }
        if !self.writes_block(backend.read(cx)) {
            return false;
        }
        backend.update(cx, |b, cx| {
            // Only a Classic picker owns its selection. The AUTO rail and chart stay live.
            let initial = if self.table(b).is_none()
                && b.workspace_mode(&self.group) == moon_core::config::WorkspaceMode::Classic
                && let Some(picker) = picker
            {
                let Some(cores) = TableCores::from_selection(picker) else {
                    return;
                };
                cores
            } else {
                TableCores::All
            };
            b.edit_block(
                &self.group,
                &self.name,
                |entry| {
                    let settings = entry.settings.get_or_insert_with(|| {
                        let table = TableBlock {
                            cores: initial,
                            real: None,
                            filter_row: None,
                            columns: None,
                        };
                        if kind_of(&self.name) == Some(BlockKind::Report) {
                            BlockSettings::Report(ReportBlock {
                                table,
                                filters: None,
                                show_comment: None,
                            })
                        } else {
                            BlockSettings::Table(table)
                        }
                    });
                    edit(settings);
                },
                cx,
            );
            self.shown.replace(Self::snapshot(self, b));
        });
        true
    }

    /// Edit common fields without replacing a Report's filters.
    pub(crate) fn edit_table(
        &self,
        backend: &Entity<Backend>,
        picker: Option<&HashSet<u64>>,
        cx: &mut App,
        edit: impl FnOnce(&mut TableBlock),
    ) -> bool {
        self.edit_settings(backend, picker, cx, |settings| match settings {
            BlockSettings::Table(table) => edit(table),
            BlockSettings::Report(report) => edit(&mut report.table),
            _ => {}
        })
    }

    /// Never publish an instance's column choice to the profile.
    pub(crate) fn set_visible(
        &self,
        backend: &Entity<Backend>,
        picker: Option<&HashSet<u64>>,
        id: &str,
        keys: Vec<String>,
        cx: &mut App,
    ) {
        if self.writes_block(backend.read(cx)) {
            self.edit_table(backend, picker, cx, |t| {
                t.columns.get_or_insert_with(TableColumns::default).visible = keys;
            });
        } else {
            set_visible(backend, id, keys, cx);
        }
    }

    /// Consume an order notification only for a journal-owned table. A resize is not a drag.
    pub(crate) fn save_order(
        &self,
        backend: &Entity<Backend>,
        picker: Option<&HashSet<u64>>,
        state: &Entity<MoonDataTableState>,
        seen: &mut Vec<SharedString>,
        cx: &mut App,
    ) -> bool {
        if !self.writes_block(backend.read(cx)) {
            return false;
        }
        if remember_column_order(seen, &state.read(cx).column_order) {
            self.edit_table(backend, picker, cx, |t| {
                t.columns.get_or_insert_with(TableColumns::default).order =
                    seen.iter().map(ToString::to_string).collect();
            });
        }
        true
    }
}
