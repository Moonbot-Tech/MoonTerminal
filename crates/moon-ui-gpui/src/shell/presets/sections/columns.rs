//! Shared dock visibility, group Report order and Classic Orders payloads.

use moon_core::config::WindowLayout;
use moon_core::config::presets::sections::columns::{ColumnsSection, TableColumns};
use moon_ui::{DockAreaState, PanelInfo, PanelState};

use super::*;
use crate::panels::{OrdersPanel, ReportPanel};
use crate::persistence::dock_persist::{DockMap, StoredDock, panel_state_with_group};
use crate::persistence::table_persist::{self as tables, PresetColumns};

/// Capture and refresh panel-owned column preferences without touching widths.
pub(crate) struct Columns;

/// Find the exact instance regardless of the split or side that contains it.
fn panel_info<'a>(state: &'a DockAreaState, name: &str) -> Option<&'a PanelInfo> {
    /// Structural nodes carry no table settings of their own.
    fn find<'a>(node: &'a PanelState, name: &str) -> Option<&'a PanelInfo> {
        if node.panel_name == name {
            return Some(&node.info);
        }
        node.children.iter().find_map(|child| find(child, name))
    }
    find(&state.center, name).or_else(|| {
        [&state.left_dock, &state.right_dock, &state.bottom_dock]
            .into_iter()
            .flatten()
            .find_map(|side| find(&side.panel, name))
    })
}

/// A hidden instance keeps its own payload until it returns to the dock.
pub(crate) fn saved_info<'a>(dock: Option<&'a StoredDock>, name: &str) -> Option<&'a PanelInfo> {
    let dock = dock?;
    panel_info(&dock.dock, name).or_else(|| dock.hidden.get(name).map(|p| &p.info))
}

fn orders_info_mut(state: &mut DockAreaState) -> Option<&mut PanelInfo> {
    /// Walk structural nodes without reading any filters from other panels.
    fn find(node: &mut PanelState) -> Option<&mut PanelInfo> {
        if node.panel_name == "Orders" {
            return Some(&mut node.info);
        }
        node.children.iter_mut().find_map(find)
    }
    find(&mut state.center).or_else(|| {
        [
            &mut state.left_dock,
            &mut state.right_dock,
            &mut state.bottom_dock,
        ]
        .into_iter()
        .flatten()
        .find_map(|side| find(&mut side.panel))
    })
}

/// Update only the Orders list, never the temporary Auto topology or other panel settings.
/// If Classic has not been built yet the panel payload waits alongside the hidden panels.
pub(crate) fn store_order(docks: &mut DockMap, group: &str, keys: &[String]) {
    let stored = docks.entry(group.to_string()).or_default();
    let info = orders_info_mut(&mut stored.dock).unwrap_or_else(|| {
        &mut stored
            .hidden
            .entry("Orders".into())
            .or_insert_with(|| panel_state_with_group("Orders", group))
            .info
    });
    if let PanelInfo::Panel(Value::Object(payload)) = info {
        payload.insert("column_order".into(), serde_json::json!(keys));
    }
}

/// Complete unresolved personal visibility from the first asynchronous app_meta seed.
pub(crate) fn seed_report(
    state: &mut moon_core::config::presets::PresetState,
    keys: &[String],
) -> bool {
    use moon_core::config::presets::{MINE_AUTO, MINE_MANUAL};
    let mut changed = false;
    let keys = ReportPanel::preset_visible_columns(keys);
    for store in state
        .baselines
        .values_mut()
        .chain(state.groups.values_mut().map(|g| &mut g.memory))
        .chain(std::iter::once(&mut state.profile_memory))
    {
        for id in [MINE_AUTO, MINE_MANUAL] {
            if let Some(value) = store
                .get_mut(&id.into())
                .and_then(|sections| sections.get_mut("columns"))
                && let Ok(mut columns) = serde_json::from_value::<ColumnsSection>(value.clone())
                && columns.report.visible.is_empty()
            {
                columns.report.visible.clone_from(&keys);
                *value = serde_json::json!(columns);
                changed = true;
            }
        }
    }
    changed
}

/// A visible drag is recorded per group even if its Auto dock cannot be persisted.
pub(crate) fn saved(
    layout: &WindowLayout,
    group: &str,
    dock: Option<&StoredDock>,
) -> ColumnsSection {
    let info = saved_info(dock, "Orders");
    let mut orders = OrdersPanel::preset_columns(info);
    let visible = |base| {
        layout
            .table_visible_columns
            .get(&tables::ctx_id(base, false))
            .filter(|keys| !keys.is_empty())
            .cloned()
    };
    if let Some(keys) = visible("orders-table") {
        orders.visible = keys;
    }
    let mut order = tables::report_order(layout, group);
    if order.is_empty() {
        order = moon_core::db::DISPLAY_COLUMNS
            .iter()
            .map(|s| s.to_string())
            .collect();
    }
    ColumnsSection {
        orders,
        report: TableColumns {
            order,
            visible: visible("report-table-v2").unwrap_or_default(),
        },
    }
}

/// Write only non-empty lists, leaving unmentioned preferences and all widths unchanged.
pub(crate) fn update(layout: &mut WindowLayout, group: &str, columns: &ColumnsSection) -> bool {
    let mut changed = false;
    let report_visible = if columns.report.visible.is_empty() {
        Vec::new()
    } else {
        ReportPanel::preset_visible_columns(&columns.report.visible)
    };
    for (store, key, values) in [
        (
            &mut layout.table_column_order,
            tables::report_order_id(group),
            &columns.report.order,
        ),
        (
            &mut layout.table_visible_columns,
            tables::ctx_id("report-table-v2", false),
            &report_visible,
        ),
    ] {
        if !values.is_empty() && store.get(&key) != Some(values) {
            store.insert(key, values.clone());
            changed = true;
        }
    }
    let key = tables::ctx_id("orders-table", false);
    if !columns.orders.visible.is_empty()
        && layout.table_visible_columns.get(&key) != Some(&columns.orders.visible)
    {
        layout
            .table_visible_columns
            .insert(key, columns.orders.visible.clone());
        changed = true;
    }
    changed
}

/// Keep each shared list while a docked or detached instance still follows it.
fn mask_owned(cx: &PresetCx<'_, '_>, columns: &mut ColumnsSection) {
    use moon_core::config::presets::{
        PresetMode,
        ids::{BlockKind, kind_of},
    };
    let b = cx.shell.backend.read(cx.app);
    let copies = std::cell::OnceCell::new();
    for (kind, part) in [
        (BlockKind::Orders, &mut columns.orders),
        (BlockKind::Report, &mut columns.report),
    ] {
        let ownership =
            |name: &str| tables::column_ownership(b.block_for_mode(&cx.group, name, cx.mode));
        let (mut order, mut visible) = ownership(kind.panel_name());
        if (order || visible) && super::super::bridge::marked(&b.presets, &cx.group, cx.mode) {
            let names = copies.get_or_init(|| match cx.mode {
                PresetMode::Auto => b
                    .auto_dock_topology()
                    .map(|t| t.panel_names())
                    .unwrap_or_default(),
                PresetMode::Manual => {
                    let mut names = cx
                        .shell
                        .dock
                        .read(cx.app)
                        .topology_by_name(cx.app)
                        .panel_names();
                    let detached = super::super::detached_names(
                        &cx.group,
                        &names,
                        &b.detached,
                        b.detached_panel_windows.keys(),
                    );
                    names.extend(detached);
                    names
                }
            });
            for name in names.iter().filter(|n| kind_of(n) == Some(kind)) {
                let (o, v) = ownership(name);
                order &= o;
                visible &= v;
            }
        }
        if order {
            part.order.clear();
        }
        if visible {
            part.visible.clear();
        }
    }
}

impl SectionGlue for Columns {
    /// Match the columns codec.
    fn key(&self) -> &'static str {
        "columns"
    }

    /// Read only the initiating window directly. Other groups have their own orders.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let b = cx.shell.backend.read(cx.app);
        let mut columns = saved(&b.layout, &cx.group, b.dock_states.get(&cx.group));
        if cx.group == cx.shell.group {
            let live = cx.shell.dock.read(cx.app).dump(cx.app);
            if let Some(info) = panel_info(&live, "Orders") {
                columns.orders.order = OrdersPanel::preset_columns(Some(info)).order;
            }
        }
        mask_owned(cx, &mut columns);
        serde_json::to_value(columns).ok()
    }

    /// Update the retained dump too, as Auto cannot persist a Classic dock.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(mut columns) = serde_json::from_value::<ColumnsSection>(value.clone()) {
            mask_owned(cx, &mut columns);
            cx.shell.backend.update(cx.app, |b, app| {
                b.layout_dirty |= update(&mut b.layout, &cx.group, &columns);
                if !columns.orders.order.is_empty() {
                    store_order(&mut b.dock_states, &cx.group, &columns.orders.order);
                    b.dock_dirty = true;
                }
                app.emit(PresetColumns {
                    group: cx.group.clone(),
                    orders: columns.orders.order,
                    report: !columns.report.order.is_empty(),
                    orders_visibility: !columns.orders.visible.is_empty(),
                    report_visibility: !columns.report.visible.is_empty(),
                });
            });
        }
        ApplyReport::default()
    }
}
