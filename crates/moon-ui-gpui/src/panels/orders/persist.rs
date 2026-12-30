//! Per-context column persistence, view restore, and the mutate/persist helpers.

use super::*;
use crate::panels::instance::PanelSubscription as _;

impl OrdersPanel {
    /// Borrow the Classic picker without broadcasting or changing its selection.
    pub(crate) fn editor_selection(&self) -> &std::collections::HashSet<u64> {
        &self.sel_cores
    }

    /// The live trade type can be newer than the last Classic dock dump.
    pub(crate) fn editor_trade_kind(
        &self,
    ) -> moon_core::config::presets::sections::blocks::TableKind {
        self.view.kind.into()
    }

    /// Apply group order to dock followers without persisting the sender's own drag twice.
    pub(super) fn observe_preset_columns(backend: &Entity<Backend>, cx: &mut Context<Self>) {
        crate::persistence::table_persist::TableBinding::observe_visibility(
            backend,
            cx,
            |p| (&p.block, &p.widths_id),
            Self::follow_columns,
        );
        cx.subscribe(
            backend,
            |this, _, event: &crate::persistence::table_persist::PresetColumns, cx| {
                if this.block.is_preview() || this.widths_id.ends_with(":win") {
                    return;
                }
                let (order_owned, visible_owned) =
                    this.block.column_ownership(this.backend.read(cx));
                if event.orders_visibility && !visible_owned {
                    this.follow_columns(cx);
                    cx.notify();
                }
                if this.group == event.group && !event.orders.is_empty() {
                    let known = OrdCol::ALL.map(OrdCol::key);
                    let order = crate::persistence::table_persist::merge_column_order(
                        &event.orders,
                        &known,
                    );
                    this.dock_order = order.into_iter().map(SharedString::from).collect();
                    if order_owned || this.col_order_cache == this.dock_order {
                        return;
                    }
                    this.col_order_cache.clone_from(&this.dock_order);
                    this.table_state.update(cx, |state, _| {
                        state.column_order = this.col_order_cache.clone()
                    });
                    cx.notify();
                    if !moon_core::config::presets::ids::is_copy(&this.block.name) {
                        let view = cx.entity();
                        cx.defer(move |app| Self::persist(&view, app));
                    }
                }
            },
        )
        .until_release(cx);
    }

    /// A shared visibility edit changes the projected cells without moving the headers.
    fn follow_columns(&mut self, cx: &mut Context<Self>) {
        self.apply_ctx_columns(cx);
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
    }

    /// Read the same trade type that restoring this dock instance would supply.
    pub(crate) fn editor_kind(
        info: Option<&PanelInfo>,
    ) -> moon_core::config::presets::sections::blocks::TableKind {
        info.map(view_from_info).unwrap_or_default().kind.into()
    }

    /// Capture the retained Classic order when Auto owns the live dock.
    pub(crate) fn preset_columns(
        info: Option<&PanelInfo>,
    ) -> moon_core::config::presets::sections::columns::TableColumns {
        let view = info.map(view_from_info).unwrap_or_default();
        let order = info.map(column_order_from_info).unwrap_or_default();
        moon_core::config::presets::sections::columns::TableColumns {
            visible: view
                .visible_columns()
                .iter()
                .map(|col| col.key().to_string())
                .collect(),
            order: if order.is_empty() {
                OrdCol::ALL
                    .iter()
                    .map(|col| col.key().to_string())
                    .collect()
            } else {
                order.iter().map(ToString::to_string).collect()
            },
        }
    }

    /// Reconstruct the panel from `docks.json` before the first row-cache build.
    ///
    /// The retained core filter still comes from the Profit Monitor broadcast.
    pub fn restored(
        backend: Entity<Backend>,
        group: String,
        info: &PanelInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_block(
            backend,
            BlockCx::first(BlockKind::Orders, &group),
            info,
            window,
            cx,
        )
    }

    /// Restore one instance from its own payload before materializing any rows.
    pub(crate) fn for_block(
        backend: Entity<Backend>,
        block: BlockCx,
        info: &PanelInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::without_cached_rows(backend, block.clone(), window, cx);
        this.view = view_from_info(info);
        // The coin filter persists beside the view's other filters. `set_value` emits no Change, so
        // the mirror is set by hand; the rebuild below then filters by it.
        if let Some(coin) = coin_from_info(info) {
            this.coin_input
                .update(cx, |input, cx| input.set_value(coin.clone(), window, cx));
            this.coin_query = coin;
        }
        // The strategy mask persists beside the coin filter, the same way. A layout saved before
        // the mask existed has no key and restores an empty mask, so an upgrade hides nothing.
        if let Some(mask) = strategy_mask_from_info(info) {
            this.strategy_mask_input
                .update(cx, |input, cx| input.set_value(mask.clone(), window, cx));
            this.set_strategy_mask(mask);
        }
        this.dock_columns = this.view.columns;
        this.dock_kind = this.view.kind;
        this.dock_order = if moon_core::config::presets::ids::is_copy(&block.name) {
            let dock = this.backend.read(cx).dock_states.get(&this.group);
            crate::shell::presets::sections::columns::saved_info(dock, "Orders")
                .map(column_order_from_info)
                .unwrap_or_default()
        } else {
            column_order_from_info(info)
        };
        this.set_block(block, cx);
        this
    }

    /// Apply a valid visible-column sort saved for the current dock/window context.
    pub(super) fn apply_ctx_sort(&mut self, cx: &mut Context<Self>) {
        let saved =
            crate::persistence::table_persist::saved_sort(self.backend.read(cx), &self.widths_id);
        self.view.header_sort = saved.and_then(|preference| {
            OrdCol::from_key(&preference.column)
                .filter(|column| self.view.shows(*column))
                .map(|column| (column, preference.ascending))
        });
        self.sync_sort_indicator(cx);
    }

    /// Persist the active header override, or remove the entry for the legacy default order.
    pub(super) fn save_ctx_sort(&self, cx: &mut App) {
        let preference = self.view.header_sort.map(|(column, ascending)| {
            moon_core::config::TableSortPreference {
                column: column.key().to_string(),
                ascending,
            }
        });
        crate::persistence::table_persist::set_sort(&self.backend, &self.widths_id, preference, cx);
    }

    /// Keep MoonUI's arrow aligned with the panel-owned comparator state.
    pub(super) fn sync_sort_indicator(&self, cx: &mut Context<Self>) {
        self.table_state
            .update(cx, |state, _| match self.view.header_sort {
                Some((column, ascending)) => state.set_sort(column.key(), ascending),
                None => state.sort_column = None,
            });
    }

    /// Apply a saved per-context visible-column set for `widths_id`, when valid.
    ///
    /// Docked `:dock` and detached `:win` modes use distinct shared-storage entries. An empty or
    /// invalid entry with no recognized keys leaves the current view intact rather than producing
    /// an empty table.
    pub(super) fn apply_ctx_columns(&mut self, cx: &App) {
        if let Some(keys) = self.block.visible(self.backend.read(cx), &self.widths_id) {
            let mask = keys
                .iter()
                .filter_map(|k| OrdCol::from_key(k))
                .fold(0u32, |m, c| m | c.bit());
            if mask != 0 {
                self.view.columns = mask;
            }
        }
    }

    /// Save the current visible-column set in per-context storage under `widths_id`.
    ///
    /// Called by [`Self::mutate`] when the visibility mask changes.
    pub(super) fn save_ctx_columns(&self, cx: &mut App) {
        let keys: Vec<String> = self
            .view
            .visible_columns()
            .iter()
            .map(|c| c.key().to_string())
            .collect();
        self.block.set_visible(
            &self.backend,
            Some(&self.sel_cores),
            &self.widths_id,
            keys,
            cx,
        );
    }

    /// Mutate the copyable view state and, only when it changes, rebuild, repaint, and persist it.
    ///
    /// Dock dumping occurs at the `App` level after releasing the panel borrow because
    /// `dock.dump()` reads this panel and would otherwise re-enter it.
    pub(super) fn mutate(view: &Entity<Self>, app: &mut App, f: impl FnOnce(&mut OrdersViewState)) {
        let changed = view.update(app, |this, cx| {
            let mut next = this.view;
            f(&mut next);
            if next != this.view {
                let cols_changed = next.columns != this.view.columns;
                if next.kind != this.view.kind
                    && !this
                        .block
                        .edit_table(&this.backend, Some(&this.sel_cores), cx, |table| {
                            table.real = Some(next.kind.into());
                        })
                {
                    this.dock_kind = next.kind;
                }
                if next
                    .header_sort
                    .is_some_and(|(column, _)| !next.shows(column))
                {
                    next.header_sort = None;
                }
                let sort_changed = next.header_sort != this.view.header_sort;
                this.view = next;
                if sort_changed {
                    this.sync_sort_indicator(cx);
                    this.save_ctx_sort(cx);
                }
                let backend = this.backend.clone();
                this.rebuild_cache(backend.read(cx));
                // Persist a changed visible-column set through the shared per-context descriptor.
                if cols_changed {
                    this.save_ctx_columns(cx);
                }
                cx.notify();
                true
            } else {
                false
            }
        });
        if changed {
            Self::persist(view, app);
        }
    }

    /// Dump the current dock layout to backend state for `docks.json` persistence.
    ///
    /// Order-view changes emit no `DockEvent`, so this panel persists them directly to prevent the
    /// sort and filter state from resetting when reopened.
    pub(super) fn persist(view: &Entity<Self>, app: &mut App) {
        let (dock, group, backend) = {
            let p = view.read(app);
            (p.dock.clone(), p.group.clone(), p.backend.clone())
        };
        let Some(dock) = dock.and_then(|d| d.upgrade()) else {
            return;
        };
        let state = dock.read(app).dump(app);
        backend.update(app, |b, _| {
            b.store_classic_dock_state(group, state);
        });
    }
}

/// Restore persisted view fields from `PanelInfo`, keeping defaults for absent fields.
///
/// The core selection is stored outside [`OrdersViewState`] and intentionally omitted from
/// persistence, so restored panels start with all cores.
fn view_from_info(info: &PanelInfo) -> OrdersViewState {
    let mut v = OrdersViewState::default();
    if let PanelInfo::Panel(j) = info {
        if let Some(p) = j.get("primary").and_then(|x| x.as_u64()) {
            v.primary = PrimarySort::from_u8(p as u8);
        }
        if let Some(k) = j.get("kind").and_then(|x| x.as_u64()) {
            v.kind = OrderKind::from_u8(k as u8);
        }
        // Absent in every layout saved before the origin filter existed; the default (All) then
        // stands, so an upgrade shows the same rows as before.
        if let Some(o) = j
            .get("origin")
            .and_then(|x| x.as_u64())
            .and_then(|x| u8::try_from(x).ok())
        {
            v.origin = OrderOrigin::from_u8(o);
        }
        if let Some(n) = j.get("newest_first").and_then(|x| x.as_bool()) {
            v.newest_first = n;
        }
        if let Some(o) = j.get("only_current").and_then(|x| x.as_bool()) {
            v.only_current_market = o;
        }
        if let Some(m) = j.get("main_on_top").and_then(|x| x.as_u64()) {
            v.main_on_top = MainOnTop::from_u8(m as u8);
        }
        // Convert visible-column keys to a mask. A missing or empty list, or one containing no valid
        // keys, retains the all-visible default instead of producing an empty table.
        if let Some(arr) = j.get("columns").and_then(|x| x.as_array()) {
            let mask = arr
                .iter()
                .filter_map(|x| x.as_str())
                .filter_map(OrdCol::from_key)
                .fold(0u32, |m, c| m | c.bit());
            if mask != 0 {
                v.columns = mask;
            }
        }
    }
    v
}

/// The saved coin filter, trimmed, or `None` when there is none to restore.
fn coin_from_info(info: &PanelInfo) -> Option<String> {
    text_from_info(info, "coin")
}

/// The saved strategy mask, trimmed, or `None` when there is none to restore.
///
/// Absent in every layout saved before the mask existed; `None` then leaves the mask empty, which
/// keeps every row.
fn strategy_mask_from_info(info: &PanelInfo) -> Option<String> {
    text_from_info(info, "strategy_mask")
}

/// A saved text filter under `key`, trimmed, or `None` when it is absent, not a string, or blank.
fn text_from_info(info: &PanelInfo, key: &str) -> Option<String> {
    let PanelInfo::Panel(j) = info else {
        return None;
    };
    j.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Read drag-defined column order from `PanelInfo` as a list of recognized [`OrdCol`] keys.
///
/// Ignoring unknown keys tolerates stale or malformed persistence data. An empty result leaves the
/// table's default [`OrdCol::ALL`] order in effect.
pub(super) fn column_order_from_info(info: &PanelInfo) -> Vec<SharedString> {
    let PanelInfo::Panel(j) = info else {
        return Vec::new();
    };
    j.get("column_order")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .filter(|s| OrdCol::from_key(s).is_some())
                .map(SharedString::from)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
