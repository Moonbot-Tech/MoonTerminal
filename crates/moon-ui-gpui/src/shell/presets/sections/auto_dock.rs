//! Auto presets carry the shared topology and the requested active tabs.

use moon_core::config::presets::{PresetMode, PresetNode, PresetTopology};

use super::*;
use crate::shell::presets::topology;

/// A topology revision alone cannot convey an active-tab-only change.
pub(crate) struct AutoApplied(pub PresetTopology);
impl gpui::EventEmitter<AutoApplied> for crate::Backend {}

/// Remember a requested top tab across mode flips and the reopening of a closed Auto group.
fn selected_tab(node: &PresetNode) -> Option<&str> {
    match node {
        PresetNode::Tabs {
            active: Some(name), ..
        } => crate::shell::workspace::auto_workspace_tab_to_persist(true, false, name),
        PresetNode::Split { children, .. } => {
            children.iter().find_map(|(node, _)| selected_tab(node))
        }
        _ => None,
    }
}

/// The existing backend publisher fans changes out to every open Auto dock.
pub(crate) struct AutoDock;

/// Read the shared preference rather than a window's temporarily fitted rail.
pub(in crate::shell) fn capture_rail(value: &mut Value, preferred: f32) {
    if preferred != moon_core::config::AUTO_WORKSPACE_RAIL_WIDTH_DEFAULT {
        value["rail_width"] = serde_json::json!(preferred);
    }
}

impl SectionGlue for AutoDock {
    /// Match the Auto layout codec.
    fn key(&self) -> &'static str {
        "auto_dock"
    }

    /// Include the live tab choices that the shared name-only authority omits.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let mut value = cx.capture_live_dock(PresetMode::Auto)?;
        capture_rail(
            &mut value,
            cx.shell.backend.read(cx.app).auto_workspace_rail_width(),
        );
        Some(value)
    }

    /// Install through the user-driven authority and reconcile the initiating window.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        let Ok(mut tree) = serde_json::from_value::<PresetTopology>(value.clone()) else {
            return ApplyReport::default();
        };
        let report = manual_dock::available(&mut tree, &cx.detached(), true);
        if tree.engine.is_some() || !tree.panel_names().is_empty() {
            super::blocks::set_engine(cx, PresetMode::Auto, tree.engine);
            cx.auto_applied = true;
            // Share preferred bases. Each receiver fits them to its own host before installation.
            let extent =
                cx.shell
                    .extent_beside_rail(cx.extent(), tree.auto_rail_width(), cx.window, cx.app);
            let dock = if tree.engine.is_some() {
                crate::shell::presets::bridge::project(&tree, extent)
            } else {
                topology::pixels(tree.clone(), extent)
            };
            cx.shell.backend.update(cx.app, |b, app| {
                if let Some(name) = selected_tab(&tree.center) {
                    let groups =
                        crate::shell::presets::other_auto_groups(&b.presets, &cx.group, |g| {
                            b.workspace_mode(g)
                        });
                    b.set_auto_workspace_tab(&cx.group, name);
                    for group in groups {
                        b.set_auto_workspace_tab(&group, name);
                    }
                }
                b.set_auto_workspace_rail_width(tree.auto_rail_width(), app);
                b.set_auto_dock_topology(dock, app);
                app.emit(AutoApplied(tree));
            });
        }
        report
    }
}
