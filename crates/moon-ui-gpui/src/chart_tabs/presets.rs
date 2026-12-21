//! Strip-only preset application. Generic membership never carries a source market.

use gpui::{App, Context};
use moon_core::config::presets::sections::{
    chart_tabs::TabKind,
    chart_view::{ChartViews, KindView},
};
use moon_core::config::{
    ChartBucket, ChartGraphicsCfg, ChartLabelsCfg, ChartTabKind, WindowLayout,
};
use moon_core::market::CandleViewCfg;

use super::{ChartTabs, common::StackSetting};
use crate::persistence::chart_persist::{self, ChartTabSpec};

/// Use the same inheritance for live stacks and saved routes. A migration-only candle
/// switch must never reach the portable chart codec.
pub(crate) fn kind_view(
    layout: &WindowLayout,
    kind: ChartTabKind,
    candle_view: Option<CandleViewCfg>,
    graphics: Option<ChartGraphicsCfg>,
    labels: Option<ChartLabelsCfg>,
    orderbook: Option<bool>,
    zone: Option<bool>,
) -> KindView {
    let mut candle_view = candle_view.unwrap_or_else(|| layout.candle_view_for(kind));
    candle_view.carried_lines = None;
    KindView {
        candle_view,
        chart_graphics: graphics.unwrap_or_else(|| layout.chart_graphics_for(kind)),
        chart_labels: Box::new(labels.unwrap_or_else(|| layout.chart_labels_for(kind).clone())),
        orderbook_enabled: Some(orderbook.unwrap_or(true)),
        show_zone: Some(zone.unwrap_or(true)),
    }
}

/// A local address is resolved only at the destination and never serialized in a preset.
#[derive(Debug, PartialEq)]
pub(crate) enum Addition {
    Add(u32, ChartBucket),
    Custom(u32, ChartBucket),
}

/// An Add request may use an existing local route or a free shared slot. A Custom
/// request may only reuse a local set of markets. Main is owned by the strip itself.
pub(crate) fn additions(
    group: &str,
    specs: &[ChartTabSpec],
    present: &[TabKind],
    wanted: &[TabKind],
) -> Vec<Addition> {
    let mut result = Vec::new();
    let local = || {
        specs.iter().filter(|s| {
            s.group == group && s.num != 0 && s.detached.is_none() && s.compare_anchor.is_none()
        })
    };
    if wanted.contains(&TabKind::Add) && !present.contains(&TabKind::Add) {
        if let Some(s) = local().find(|s| s.custom_coins.is_none()) {
            result.push(Addition::Add(s.num, s.bucket()));
        } else {
            let used: std::collections::HashSet<_> = specs
                .iter()
                .filter(|s| s.group == group)
                .map(|s| s.num)
                .collect();
            if let Some(n) = (1..=u32::MAX).find(|n| !used.contains(n)) {
                result.push(Addition::Add(n, ChartBucket::Shared));
            }
        }
    }
    if wanted.contains(&TabKind::Custom)
        && !present.contains(&TabKind::Custom)
        && let Some(s) = local().find(|s| {
            s.custom_coins
                .as_ref()
                .is_some_and(|coins| !coins.is_empty())
        })
    {
        result.push(Addition::Custom(s.num, s.bucket()));
    }
    result
}

/// AddTo is the detached-window kind in layout.toml. Presets instead distinguish
/// physical Main from docked Add and Custom stacks; comparison is a display state.
fn settings(view: &ChartViews, main: bool, kind: ChartTabKind) -> Option<Vec<StackSetting>> {
    let source = if kind == ChartTabKind::Compare {
        &view.compare
    } else if main {
        &view.main
    } else {
        &view.add_to
    };
    let mut values = Vec::new();
    if let Some(k) = source {
        values.extend([
            StackSetting::CandleView(k.candle_view),
            StackSetting::Graphics(k.chart_graphics),
            StackSetting::Labels((*k.chart_labels).clone()),
        ]);
        values.extend(k.orderbook_enabled.map(StackSetting::Orderbook));
        values.extend(k.show_zone.map(StackSetting::ShowZone));
    }
    if main {
        values.extend(view.main_detects.map(StackSetting::MainDetects));
    }
    (!values.is_empty()).then_some(values)
}

/// Closed Auto groups have no live strip to update. Preserve every other spec field.
pub(crate) fn update_closed(specs: &mut Vec<ChartTabSpec>, group: &str, view: &ChartViews) -> bool {
    if !specs.iter().any(|s| s.group == group && s.num == 0)
        && (view.main.is_some() || view.main_detects.is_some())
    {
        chart_persist::upsert(specs, group, 0, &ChartBucket::Shared, |_| {});
    }
    let mut changed = false;
    for spec in specs
        .iter_mut()
        .filter(|s| s.group == group && s.detached.is_none())
    {
        if let Some(values) = settings(view, spec.num == 0, super::apply_all::spec_kind(spec)) {
            for setting in values {
                setting.write_spec(spec);
            }
            changed = true;
        }
    }
    changed
}

/// Only an Auto strip may consume its own request. Ordinary recreation stays inert.
pub(crate) fn take_pending_add(
    state: &mut moon_core::config::presets::PresetState,
    group: &str,
    mode: moon_core::config::WorkspaceMode,
) -> bool {
    mode == moon_core::config::WorkspaceMode::AutoTrading
        && state
            .groups
            .get_mut(group)
            .is_some_and(|g| std::mem::take(&mut g.pending_auto_add))
}

impl ChartTabs {
    /// Apply only an explicit switch made while this Auto window had no live strip.
    pub(super) fn restore_pending_preset_tabs(&mut self, cx: &mut Context<Self>) {
        let pending = self.backend.update(cx, |b, _| {
            let mode = b.workspace_mode(&self.group);
            let pending = b.presets_writable && take_pending_add(&mut b.presets, &self.group, mode);
            b.presets_dirty |= pending;
            pending
        });
        if pending {
            self.add_preset_tabs(&[TabKind::Add], cx);
        }
    }

    /// Neither a comparison anchor nor a detached stack represents a portable tab.
    pub(crate) fn preset_kinds(&self, cx: &App) -> Vec<TabKind> {
        let mut kinds = vec![TabKind::Main];
        if self
            .add
            .iter()
            .any(|(_, _, s)| s.read(cx).default_kind() != ChartTabKind::Compare)
        {
            kinds.push(TabKind::Add);
        }
        let specs = &self.backend.read(cx).chart_specs;
        if self.custom.iter().any(|(n, b, s)| {
            s.read(cx).default_kind() != ChartTabKind::Compare
                && specs.iter().any(|spec| {
                    spec.matches(&self.group, *n, b)
                        && spec.custom_coins.as_ref().is_some_and(|c| !c.is_empty())
                })
        }) {
            kinds.push(TabKind::Custom);
        }
        kinds
    }

    /// Prefer the active stack when several tabs have the same kind. The chart
    /// itself supplies edits that have not yet reached the saved composition.
    pub(crate) fn preset_view(&self, cx: &App) -> ChartViews {
        let layout = &self.backend.read(cx).layout;
        let main = self.main.read(cx);
        let kind = main.default_kind();
        let primary = kind_view(
            layout,
            kind,
            main.candle_view(),
            main.chart_graphics(),
            main.chart_labels(),
            main.orderbook_enabled(),
            main.show_zone(),
        );
        let mut view = ChartViews {
            main_detects: Some(main.main_detects_on()),
            ..Default::default()
        };
        if kind == ChartTabKind::Compare {
            view.compare = Some(primary);
        } else {
            view.main = Some(primary);
        }
        let active = self.active_stack();
        for entity in active
            .iter()
            .chain(self.add.iter().chain(&self.custom).map(|(_, _, s)| s))
        {
            let stack = entity.read(cx);
            let kind = stack.default_kind();
            let slot = if kind == ChartTabKind::Compare {
                &mut view.compare
            } else {
                &mut view.add_to
            };
            slot.get_or_insert_with(|| {
                kind_view(
                    layout,
                    kind,
                    stack.candle_view(),
                    stack.chart_graphics(),
                    stack.chart_labels(),
                    stack.orderbook_enabled(),
                    stack.show_zone(),
                )
            });
        }
        view
    }

    /// Append without selecting, replacing or closing existing tabs.
    pub(crate) fn add_preset_tabs(&mut self, wanted: &[TabKind], cx: &mut Context<Self>) {
        let plan = additions(
            &self.group,
            &self.backend.read(cx).chart_specs,
            &self.preset_kinds(cx),
            wanted,
        );
        for addition in plan {
            match addition {
                Addition::Add(n, bucket) => {
                    if self.add_stack(n, &bucket).is_some()
                        || self
                            .detached
                            .iter()
                            .any(|(id, b, _)| *id == n && b == &bucket)
                    {
                        continue;
                    }
                    let panel = self.restored_add_stack(n, bucket.clone(), cx);
                    self.watch_regular_stack_target(&panel, cx);
                    self.add.push((n, bucket, panel));
                    self.add.sort_by_key(|(n, b, _)| (*n, b.clone()));
                }
                Addition::Custom(n, bucket) => self.restore_selected_custom(Some((n, bucket)), cx),
            }
            cx.notify();
        }
    }

    /// Apply to live panels and charts.json together, with no global defaults write.
    pub(crate) fn apply_preset_view(&mut self, view: &ChartViews, cx: &mut Context<Self>) {
        self.write_tab_values(false, |main, kind| settings(view, main, kind), cx);
        cx.notify();
    }
}
