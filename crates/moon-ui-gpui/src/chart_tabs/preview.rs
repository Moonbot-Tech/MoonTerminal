//! A scene uses the ordinary chart strip, stacks and GPU panes, with a snapshot of membership.
//! No host, input subscription, arrival timer or history consumer is created for these panes.

use gpui::{App, AppContext as _, Context};
use moon_core::config::{
    ChartBucket, ChartTabKind,
    presets::sections::{
        blocks::{BlockSettings, ChartBlock, ChartTab, CoinRef, CoreRef},
        chart_tabs::TabKind,
    },
};
use moon_core::session::CoreId;

use super::{
    ChartTabs, Tab, blocks,
    stack::{ChartStackEntry, SlotOwner},
};
use crate::{
    hotkeys::WindowTarget,
    panels::{ChartPanel, instance::BlockCx},
};

type Market = (CoreId, String);

/// Legacy charts still have a Main tab, even without any entry in the preset.
fn definition(block: &BlockCx) -> ChartBlock {
    if let Some(BlockSettings::Chart(chart)) = block
        .preview
        .as_ref()
        .and_then(|b| b.entry.settings.as_ref())
    {
        return chart.clone();
    }
    ChartBlock {
        tabs: vec![ChartTab {
            id: "main".into(),
            kind: TabKind::Main,
            set: None,
            coin: CoinRef::Stack,
            core: CoreRef::Active,
            view: None,
            main_detects: None,
        }],
        shown: None,
        strip: None,
    }
}

impl ChartTabs {
    /// Update presentation in place. Resolve a market only for a new or rebound reference:
    /// ordinary form edits must not make a preview follow a detect or a later open.
    pub(crate) fn set_preview(&mut self, block: BlockCx, cx: &mut Context<Self>) {
        let next = definition(&block);
        if self.block.as_ref() == Some(&next) {
            return;
        }
        let mut bindings = Vec::new();
        for (tab, num) in blocks::numbered(&next) {
            let bucket = blocks::bucket_for(tab);
            let key = match tab.kind {
                TabKind::Main => Tab::Main,
                TabKind::Add => Tab::Add(num, bucket.clone()),
                TabKind::Custom => Tab::Custom(num, bucket.clone()),
            };
            let old = self.definition(&key);
            let refresh = old
                .is_none_or(|old| old.coin != tab.coin || old.core != tab.core || old.id != tab.id);
            if old != Some(tab) {
                if key != Tab::Main && self.add_stack(num, &bucket).is_none() {
                    let stack = self.restored_add_stack(num, bucket.clone(), cx);
                    stack.update(cx, |s, _| s.origin_host.clone_from(&self.host));
                    let stacks = if tab.kind == TabKind::Custom {
                        &mut self.custom
                    } else {
                        &mut self.add
                    };
                    stacks.push((num, bucket.clone(), stack));
                }
                if refresh {
                    self.open_preview(tab, num, &bucket, cx);
                }
                self.preview_settings(&key, tab, num, &bucket, cx);
            }
            bindings.push((tab.id.clone(), key));
        }
        self.add.retain(|(n, b, _)| {
            bindings
                .iter()
                .any(|(_, key)| *key == Tab::Add(*n, b.clone()))
        });
        self.custom.retain(|(n, b, _)| {
            bindings
                .iter()
                .any(|(_, key)| *key == Tab::Custom(*n, b.clone()))
        });
        if !bindings.iter().any(|(_, key)| *key == Tab::Main) && self.includes_tab(&Tab::Main) {
            self.main
                .update(cx, |s, c| s.show_preview(Vec::new(), None, c));
        }
        self.active = bindings
            .iter()
            .find(|(id, _)| Some(id) == next.shown.as_ref())
            .or_else(|| bindings.iter().find(|(_, key)| *key == Tab::Main))
            .or_else(|| bindings.first())
            .map_or(Tab::Main, |(_, k)| k.clone());
        self.bindings = bindings;
        self.block = Some(next);
        self.sync_seen_for_active(cx);
        self.sync_inactive_chart_visibility(cx);
        cx.notify();
    }

    /// Construct and restore a pane against the same defaults as its owning stack.
    fn preview_kind(&self, num: u32, bucket: &ChartBucket, cx: &App) -> ChartTabKind {
        self.add_stack(num, bucket).map_or_else(
            || self.main.read(cx).default_kind(),
            |stack| stack.read(cx).default_kind(),
        )
    }

    /// Clearing an override has to restore the saved presentation even for an existing pane.
    fn preview_settings(
        &self,
        key: &Tab,
        tab: &ChartTab,
        num: u32,
        bucket: &ChartBucket,
        cx: &mut Context<Self>,
    ) {
        let b = self.backend.read(cx);
        let kind = self.preview_kind(num, bucket, cx);
        let mut projected = tab.clone();
        let (fallback, detects) =
            blocks::inherited_view(b, &self.group, &self.host, num, bucket, Some(kind));
        if let Some(view) = &mut projected.view {
            view.orderbook_enabled = view.orderbook_enabled.or(fallback.orderbook_enabled);
            view.show_zone = view.show_zone.or(fallback.show_zone);
        } else {
            projected.view = Some(fallback);
        }
        projected.main_detects = Some(tab.main_detects.or(detects).unwrap_or(false));
        self.apply_definition(key, &projected, cx);
    }

    /// A fixed or shared reference shadows the stack. A Custom set has a group-local number,
    /// so moving it to another strip does not change the stored source of its coins.
    fn open_preview(&self, tab: &ChartTab, num: u32, bucket: &ChartBucket, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        let live = b
            .preset_charts
            .get(&self.group)
            .and_then(|h| h.named(&self.host));
        let live = live.as_ref().map(|view| view.read(cx));
        let saved = blocks::comparison_spec(b, &self.group, num, bucket);
        let symbolic = !matches!(tab.coin, CoinRef::Stack);
        let (markets, selected) = if symbolic {
            (
                blocks::symbolic_market(
                    b,
                    &self.group,
                    b.group_window_id(&self.group),
                    &tab.coin,
                    &tab.core,
                )
                .into_iter()
                .collect(),
                None,
            )
        } else {
            match tab.kind {
                TabKind::Main => {
                    let main = live.map(|view| view.main.read(cx));
                    let open = main
                        .into_iter()
                        .flat_map(|s| s.chart_panels())
                        .filter_map(|p| p.read(cx).active_target())
                        .collect();
                    (open, main.and_then(|s| s.active_target(cx)))
                }
                TabKind::Add => (
                    live.and_then(|s| s.bound_stack(num, bucket, cx))
                        .map(|s| s.read(cx).coins(cx))
                        .unwrap_or_default(),
                    None,
                ),
                TabKind::Custom => (
                    saved
                        .and_then(|s| s.custom_coins.clone())
                        .unwrap_or_default(),
                    None,
                ),
            }
        };
        let comparison = saved
            .filter(|_| !symbolic && tab.kind == TabKind::Custom)
            .map(|s| {
                (
                    s.host.clone(),
                    s.compare_anchor.clone(),
                    s.compare_orderbook_only,
                )
            });
        let kind = self.preview_kind(num, bucket, cx);
        let mut panes = Vec::new();
        for target in markets {
            if target.1.is_empty() || panes.iter().any(|e: &ChartStackEntry| e.is(&target)) {
                continue;
            }
            let panel = cx.new(|cx| {
                ChartPanel::preview(
                    self.backend.clone(),
                    &self.group,
                    &target,
                    (num != 0).then_some(num),
                    kind,
                    cx,
                )
            });
            panes.push(ChartStackEntry::new(
                target.0,
                target.1,
                panel,
                SlotOwner::Reader,
            ));
        }
        if tab.kind == TabKind::Main {
            self.main
                .update(cx, |s, c| s.show_preview(panes, selected, c));
        } else if let Some(stack) = self.add_stack(num, bucket) {
            stack.update(cx, |s, c| {
                s.symbolic = symbolic;
                s.show_preview(panes, c);
                if let Some((origin, anchor, only)) = comparison {
                    s.origin_host = origin;
                    s.pin_all(c);
                    s.restore_compare(anchor, only, c);
                } else {
                    s.restore_compare(None, false, c);
                }
            });
        }
    }

    /// A preview strip changes only on rebind. A live neighbour can move between edits.
    pub(crate) fn is_preview(&self) -> bool {
        self.preview
    }

    /// Resolve books beside this scene slot without recording a pointer rest or a trade target.
    pub(crate) fn scene_market(&self, cx: &App) -> Option<Market> {
        match self.screen_target(cx) {
            WindowTarget::Market(m) => Some(m),
            WindowTarget::SeveralCharts => self
                .active_stack()?
                .read(cx)
                .chart_panels()
                .find_map(|p| p.read(cx).active_target()),
            WindowTarget::NoChart => None,
        }
    }
}
