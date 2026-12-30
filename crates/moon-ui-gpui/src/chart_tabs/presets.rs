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

/// Expand a preset view without inventing values for missing switches.
pub(super) fn kind_settings(view: &KindView) -> Vec<StackSetting> {
    let mut values = vec![
        StackSetting::CandleView(view.candle_view),
        StackSetting::Graphics(view.chart_graphics),
        StackSetting::Labels((*view.chart_labels).clone()),
    ];
    values.extend(view.orderbook_enabled.map(StackSetting::Orderbook));
    values.extend(view.show_zone.map(StackSetting::ShowZone));
    values
}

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

/// Snapshot the actual stack, including values inherited before a preset supplied a view.
pub(super) fn stack_view(stack: &super::AddChartStack, layout: &WindowLayout) -> KindView {
    kind_view(
        layout,
        stack.default_kind(),
        stack.candle_view(),
        stack.chart_graphics(),
        stack.chart_labels(),
        stack.orderbook_enabled(),
        stack.show_zone(),
    )
}

/// The display settings of one docked tab.
pub(crate) struct TabView {
    pub main: bool,
    pub kind: ChartTabKind,
    pub view: KindView,
}

impl TabView {
    /// The preset slot this tab reads. Main shares only the comparison slot with the others.
    fn slot(self, views: &mut ChartViews) -> (&mut Option<KindView>, KindView) {
        let slot = if self.kind == ChartTabKind::Compare {
            &mut views.compare
        } else if self.main {
            &mut views.main
        } else {
            &mut views.add_to
        };
        (slot, self.view)
    }
}

/// The first tab of each kind speaks for its kind.
pub(crate) fn representative(tabs: Vec<TabView>, main_detects: bool) -> ChartViews {
    let mut views = ChartViews {
        main_detects: Some(main_detects),
        ..Default::default()
    };
    for tab in tabs {
        let (slot, view) = tab.slot(&mut views);
        slot.get_or_insert(view);
    }
    views
}

/// Drop a remembered kind that one of its tabs still shows. Writing it again would give
/// that tab's settings to all its neighbours.
pub(crate) fn keep_shown(wanted: &mut ChartViews, tabs: Vec<TabView>) {
    for tab in tabs {
        let (slot, view) = tab.slot(wanted);
        slot.take_if(|wanted| *wanted == view);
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
            s.host == chart_persist::FIRST_HOST
                && s.group == group
                && s.num != 0
                && s.detached.is_none()
                && s.compare_anchor.is_none()
        })
    };
    if wanted.contains(&TabKind::Add) && !present.contains(&TabKind::Add) {
        if let Some(s) = local().find(|s| s.custom_coins.is_none()) {
            result.push(Addition::Add(s.num, s.bucket()));
        } else {
            let used: std::collections::HashSet<_> = specs
                .iter()
                .filter(|s| s.host == chart_persist::FIRST_HOST && s.group == group)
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
    let mut values = source.as_ref().map(kind_settings).unwrap_or_default();
    if main {
        values.extend(view.main_detects.map(StackSetting::MainDetects));
    }
    (!values.is_empty()).then_some(values)
}

/// Closed Auto groups have no live strip to update. Preserve every other spec field.
pub(crate) fn update_closed(specs: &mut Vec<ChartTabSpec>, group: &str, view: &ChartViews) -> bool {
    if !specs
        .iter()
        .any(|s| s.host == chart_persist::FIRST_HOST && s.group == group && s.num == 0)
        && (view.main.is_some() || view.main_detects.is_some())
    {
        chart_persist::upsert(
            specs,
            group,
            chart_persist::FIRST_HOST,
            0,
            &ChartBucket::Shared,
            |_| {},
        );
    }
    let mut changed = false;
    for spec in specs
        .iter_mut()
        .filter(|s| s.host == chart_persist::FIRST_HOST && s.group == group && s.detached.is_none())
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
            let pending = b.presets_writable
                && if self.host == chart_persist::FIRST_HOST {
                    take_pending_add(&mut b.presets, &self.group, mode)
                } else {
                    b.presets.groups.get_mut(&self.group).is_some_and(|g| {
                        let live = match mode {
                            moon_core::config::WorkspaceMode::Classic => &mut g.live_manual,
                            moon_core::config::WorkspaceMode::AutoTrading => &mut g.live_auto,
                        };
                        live.pending_add.remove(&self.host)
                    })
                };
            b.presets_dirty |= pending;
            pending
        });
        if !pending {
            return;
        }
        if self.host == chart_persist::FIRST_HOST {
            self.add_preset_tabs(&[TabKind::Add], cx);
        } else if self.add.is_empty() {
            let bucket = ChartBucket::Shared;
            let panel = self.restored_add_stack(1, bucket.clone(), cx);
            self.watch_regular_stack_target(&panel, cx);
            self.add.push((1, bucket, panel));
            self.sync_inactive_chart_visibility(cx);
            cx.notify();
        }
    }

    /// Loans stay visible but only the owning host can capture their portable names or numbers.
    pub(crate) fn preset_numbers(&self, cx: &App) -> std::collections::BTreeMap<String, u32> {
        use super::Tab;
        if self.block.is_some() {
            return self
                .bindings
                .iter()
                .map(|(id, key)| {
                    (
                        id.clone(),
                        match key {
                            Tab::Main => 0,
                            Tab::Add(n, _) | Tab::Custom(n, _) => *n,
                        },
                    )
                })
                .collect();
        }
        let mut numbers = std::collections::BTreeMap::from([("main".to_owned(), 0)]);
        for (id, slots) in [("add", &self.add), ("set", &self.custom)] {
            let active = self.active_stack();
            if let Some((num, _, _)) = slots
                .iter()
                .filter(|(n, bucket, stack)| {
                    let stack = stack.read(cx);
                    stack.origin_host == self.host
                        && stack.default_kind() != ChartTabKind::Compare
                        && (id == "add"
                            || self.backend.read(cx).chart_specs.iter().any(|spec| {
                                spec.matches(&self.group, &stack.origin_host, *n, bucket)
                                    && spec
                                        .custom_coins
                                        .as_ref()
                                        .is_some_and(|coins| !coins.is_empty())
                            }))
                })
                .min_by_key(|(_, _, stack)| active.as_ref() != Some(stack))
            {
                numbers.insert(id.to_owned(), *num);
            }
        }
        numbers
    }

    /// Neither a loan, a comparison anchor nor a detached stack represents a portable tab.
    pub(crate) fn preset_kinds(&self, cx: &App) -> Vec<TabKind> {
        let mut kinds = vec![TabKind::Main];
        if self.add.iter().any(|(_, _, s)| {
            let stack = s.read(cx);
            stack.origin_host == self.host && stack.default_kind() != ChartTabKind::Compare
        }) {
            kinds.push(TabKind::Add);
        }
        let specs = &self.backend.read(cx).chart_specs;
        if self.custom.iter().any(|(n, b, s)| {
            let stack = s.read(cx);
            stack.origin_host == self.host
                && stack.default_kind() != ChartTabKind::Compare
                && specs.iter().any(|spec| {
                    spec.matches(&self.group, &stack.origin_host, *n, b)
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
        representative(self.tab_views(cx), self.main.read(cx).main_detects_on())
    }

    /// Resolve Main's live view without looking up a spec that may predate the current stack.
    pub(super) fn main_view(&self, cx: &App) -> KindView {
        let main = self.main.read(cx);
        kind_view(
            &self.backend.read(cx).layout,
            main.default_kind(),
            main.candle_view(),
            main.chart_graphics(),
            main.chart_labels(),
            main.orderbook_enabled(),
            main.show_zone(),
        )
    }

    /// Main, then the active stack, then the others in strip order.
    pub(crate) fn tab_views(&self, cx: &App) -> Vec<TabView> {
        let layout = &self.backend.read(cx).layout;
        let main = self.main.read(cx);
        let kind = main.default_kind();
        let mut tabs = vec![TabView {
            main: true,
            kind,
            view: self.main_view(cx),
        }];
        let active = self.active_stack();
        let stacks = self.add.iter().chain(&self.custom).map(|(_, _, s)| s);
        tabs.extend(active.iter().chain(stacks).map(|entity| {
            let stack = entity.read(cx);
            let kind = stack.default_kind();
            TabView {
                main: false,
                kind,
                view: stack_view(stack, layout),
            }
        }));
        tabs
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
                        || self.detached_slot(&self.host, n, &bucket, cx).is_some()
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
