//! Per-group chart overrides without global defaults, identifiers or detached windows.

use crate::chart_tabs::presets::kind_view;
use crate::persistence::chart_persist::ChartTabSpec;
use moon_core::config::presets::sections::chart_view::ChartViews;
use moon_core::config::{ChartTabKind, WindowLayout};

use super::*;

/// A representative docked tab supplies each kind's explicit values. Missing slots
/// resolve through the same inheritance chain as the chart itself.
pub(in crate::shell::presets) fn saved(
    group: &str,
    layout: &WindowLayout,
    specs: &[ChartTabSpec],
) -> ChartViews {
    let local = || {
        specs
            .iter()
            .filter(|s| s.group == group && s.detached.is_none())
    };
    let main = local().find(|s| s.num == 0);
    let add = local().find(|s| s.num != 0 && s.compare_anchor.is_none());
    let compare = local().find(|s| s.compare_anchor.is_some());
    let resolve = |spec: Option<&ChartTabSpec>, kind| {
        kind_view(
            layout,
            kind,
            spec.and_then(|s| s.candle_view),
            spec.and_then(|s| s.chart_graphics),
            spec.and_then(|s| s.chart_labels.clone()),
            spec.and_then(|s| s.orderbook_enabled),
            spec.and_then(|s| s.show_zone),
        )
    };
    ChartViews {
        main: main
            .is_none_or(|s| s.compare_anchor.is_none())
            .then(|| resolve(main, ChartTabKind::Main)),
        add_to: add.map(|s| resolve(Some(s), ChartTabKind::Main)),
        compare: compare.map(|s| resolve(Some(s), ChartTabKind::Compare)),
        main_detects: Some(main.and_then(|s| s.main_detects).unwrap_or(false)),
    }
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
            if let Some(tabs) = chart_tabs::strip(&cx.shell.backend, &cx.group, cx.app) {
                tabs.update(cx.app, |tabs, app| tabs.apply_preset_view(&view, app));
            } else {
                cx.shell.backend.update(cx.app, |b, _| {
                    b.chart_specs_dirty |= crate::chart_tabs::presets::update_closed(
                        &mut b.chart_specs,
                        &cx.group,
                        &view,
                    );
                });
            }
        }
        ApplyReport::default()
    }
}
