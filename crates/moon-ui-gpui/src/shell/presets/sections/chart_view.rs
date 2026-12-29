//! Per-group chart overrides without global defaults, identifiers or detached windows.

use gpui::{App, Entity};

use crate::chart_tabs::presets::{TabView, keep_shown, kind_view, representative};
use crate::persistence::chart_persist::ChartTabSpec;
use moon_core::config::presets::sections::chart_view::ChartViews;
use moon_core::config::{ChartBucket, ChartTabKind, WindowLayout};

use super::*;

/// Read each docked tab of a closed window. Missing slots resolve through the same
/// inheritance chain as the chart itself, and Main exists even without a saved spec.
pub(in crate::shell::presets) fn closed_tabs(
    group: &str,
    layout: &WindowLayout,
    specs: &[ChartTabSpec],
) -> Vec<TabView> {
    let blank = ChartTabSpec::new(group.to_owned(), 0, ChartBucket::Shared);
    let mut docked: Vec<_> = specs
        .iter()
        .filter(|s| {
            s.host == crate::persistence::chart_persist::FIRST_HOST
                && s.group == group
                && s.detached.is_none()
        })
        .collect();
    if docked.iter().all(|s| s.num != 0) {
        docked.push(&blank);
    }
    docked
        .into_iter()
        .map(|spec| {
            let kind = ChartTabKind::of(false, spec.compare_anchor.is_some());
            TabView {
                main: spec.num == 0,
                kind,
                view: kind_view(
                    layout,
                    kind,
                    spec.candle_view,
                    spec.chart_graphics,
                    spec.chart_labels.clone(),
                    spec.orderbook_enabled,
                    spec.show_zone,
                ),
            }
        })
        .collect()
}

/// A representative docked tab supplies each kind's explicit values.
pub(in crate::shell::presets) fn saved(
    group: &str,
    layout: &WindowLayout,
    specs: &[ChartTabSpec],
) -> ChartViews {
    let main_detects = specs
        .iter()
        .find(|s| {
            s.host == crate::persistence::chart_persist::FIRST_HOST
                && s.group == group
                && s.detached.is_none()
                && s.num == 0
        })
        .and_then(|s| s.main_detects);
    representative(
        closed_tabs(group, layout, specs),
        main_detects.unwrap_or(false),
    )
}

/// Write the view to the group's live strip, or to its saved tabs while it is closed.
/// With `keep_tabs` a tab beside Main changes only when none of its kind shows the value.
pub(crate) fn apply_views(
    backend: &Entity<crate::Backend>,
    group: &str,
    mut view: ChartViews,
    keep_tabs: bool,
    cx: &mut App,
) {
    if crate::chart_tabs::blocks::chart(
        backend.read(cx),
        group,
        crate::persistence::chart_persist::FIRST_HOST,
    )
    .is_some()
    {
        return;
    }
    if let Some(tabs) = chart_tabs::strip(backend, group, cx) {
        tabs.update(cx, |tabs, app| {
            if keep_tabs {
                keep_shown(&mut view, tabs.tab_views(app));
            }
            tabs.apply_preset_view(&view, app);
        });
        return;
    }
    backend.update(cx, |b, _| {
        if keep_tabs {
            keep_shown(&mut view, closed_tabs(group, &b.layout, &b.chart_specs));
        }
        b.chart_specs_dirty |=
            crate::chart_tabs::presets::update_closed(&mut b.chart_specs, group, &view);
    });
}

/// A preset only changes this group's chart presentation.
pub(crate) struct View;
impl SectionGlue for View {
    /// Match the per-kind view codec.
    fn key(&self) -> &'static str {
        "chart_view"
    }

    /// Read live edits from the strip and the saved projection from closed siblings.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        if let Some(tabs) = chart_tabs::strip(&cx.shell.backend, &cx.group, cx.app) {
            return serde_json::to_value(tabs.read(cx.app).preset_view(cx.app)).ok();
        }
        let b = cx.shell.backend.read(cx.app);
        serde_json::to_value(saved(&cx.group, &b.layout, &b.chart_specs)).ok()
    }

    /// Never change the layout-wide inheritance chain or any detached spec.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(view) = serde_json::from_value::<ChartViews>(value.clone()) {
            apply_views(&cx.shell.backend, &cx.group, view, cx.keep_tabs, cx.app);
        }
        ApplyReport::default()
    }
}
