//! Project local chart routes to the set of portable strip kinds.

use gpui::{App, Entity};
use moon_core::config::presets::sections::chart_tabs::{TabKind, split};

use super::*;
use crate::{Backend, chart_tabs::ChartTabs, persistence::chart_persist::ChartTabSpec};

/// Resolve the target group's strip, including a sibling Auto window.
pub(in crate::shell::presets) fn strip(
    backend: &Entity<Backend>,
    group: &str,
    cx: &App,
) -> Option<Entity<ChartTabs>> {
    let b = backend.read(cx);
    let name = crate::persistence::chart_persist::FIRST_HOST;
    if crate::chart_tabs::blocks::chart(b, group, name).is_some() {
        return None;
    }
    b.preset_charts.get(group)?.named(name)
}

/// Only Custom inputs reopen automatically. Regular routes retain settings after close.
pub(in crate::shell::presets) fn saved(group: &str, specs: &[ChartTabSpec]) -> Vec<TabKind> {
    let mut kinds = vec![TabKind::Main];
    for s in specs.iter().filter(|s| {
        s.host == crate::persistence::chart_persist::FIRST_HOST
            && s.group == group
            && s.num != 0
            && s.detached.is_none()
            && s.compare_anchor.is_none()
    }) {
        if s.custom_coins
            .as_ref()
            .is_some_and(|coins| !coins.is_empty())
        {
            kinds.push(TabKind::Custom);
            break;
        }
    }
    kinds
}

/// Apply the additive strip section before the per-kind display settings.
pub(crate) struct Tabs;
impl SectionGlue for Tabs {
    /// Match the portable strip schema.
    fn key(&self) -> &'static str {
        "chart_tabs"
    }

    /// A closed strip has no live membership. Keep its last remembered request.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let tabs = strip(&cx.shell.backend, &cx.group, cx.app)?;
        Some(serde_json::json!(tabs.read(cx.app).preset_kinds(cx.app)))
    }

    /// Missing Custom inputs are intentionally left unresolved on this machine.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        let Ok((kinds, skipped)) = split(value) else {
            return ApplyReport::default();
        };
        if let Some(tabs) = strip(&cx.shell.backend, &cx.group, cx.app) {
            tabs.update(cx.app, |tabs, app| tabs.add_preset_tabs(&kinds, app));
        }
        ApplyReport { skipped }
    }
}

/// A later Auto switch replaces an outstanding request even when its destination omits tabs.
pub(in crate::shell::presets) fn requests_add(
    sections: &moon_core::config::presets::Sections,
) -> bool {
    sections
        .get("chart_tabs")
        .and_then(|v| split(v).ok())
        .is_some_and(|(kinds, _)| kinds.contains(&TabKind::Add))
}
