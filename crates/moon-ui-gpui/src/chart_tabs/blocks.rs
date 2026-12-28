//! Project the preset's tab identities onto the live stacks of one chart block.

use gpui::{App, Context};
use moon_core::config::presets::sections::{
    blocks::{BlockSettings, ChartBlock, ChartTab, CoinRef, CoreRef},
    chart_tabs::TabKind,
};
use moon_core::config::{ChartBucket, ChartTabKind};
use moon_core::session::CoreId;

use super::{
    CUSTOM_NUM_BASE, ChartTabs, Tab,
    common::{StackSetting, set_stack_setting},
};
use crate::Backend;

/// Resolve the window's local layer before a shared AUTO entry.
fn chart<'a>(b: &'a Backend, group: &str, host: &str) -> Option<&'a ChartBlock> {
    match b.block(group, host)?.settings.as_ref()? {
        BlockSettings::Chart(block) => Some(block),
        _ => None,
    }
}

/// A legacy strip has its permanent Main tab.
pub(crate) fn has_main(b: &Backend, group: &str, host: &str) -> bool {
    chart(b, group, host).is_none_or(|block| block.tabs.iter().any(|t| t.kind == TabKind::Main))
}

/// The default number of an unnamed Add follows its ordinal among Add tabs.
fn number(tab: &ChartTab, ordinal: u32) -> u32 {
    match tab.kind {
        TabKind::Main => 0,
        TabKind::Add => tab.set.filter(|n| *n > 0).unwrap_or(ordinal),
        TabKind::Custom => {
            let n = tab.set.unwrap_or(ordinal);
            if n >= CUSTOM_NUM_BASE {
                n
            } else {
                CUSTOM_NUM_BASE + n.saturating_sub(1)
            }
        }
    }
}

/// Assign stable addresses without interpreting the opaque preset id.
fn numbered(block: &ChartBlock) -> impl Iterator<Item = (&ChartTab, u32)> {
    let (mut adds, mut sets) = (0, 0);
    block.tabs.iter().map(move |tab| {
        let ordinal = match tab.kind {
            TabKind::Main => 0,
            TabKind::Add => {
                adds += 1;
                adds
            }
            TabKind::Custom => {
                sets += 1;
                sets
            }
        };
        (tab, number(tab, ordinal))
    })
}

/// Resolve ownership even when a sibling has not yet processed the same preset notification.
pub(super) fn has_number(b: &Backend, group: &str, host: &str, n: u32) -> bool {
    chart(b, group, host)
        .is_some_and(|block| numbered(block).any(|(t, num)| t.kind == TabKind::Add && num == n))
}

/// Only a preset tab has an id to store with its spec.
pub(super) fn tab_id(b: &Backend, group: &str, host: &str, n: u32) -> Option<String> {
    let (tab, _) = numbered(chart(b, group, host)?).find(|(_, num)| *num == n)?;
    Some(tab.id.clone())
}

/// Copy only the field that the popup changed. Opening a tab never materializes its defaults.
pub(super) fn remember_setting(
    b: &mut Backend,
    group: &str,
    host: &str,
    num: u32,
    value: &StackSetting,
    cx: &mut Context<Backend>,
) {
    let Some(id) = tab_id(b, group, host, num) else {
        return;
    };
    if !matches!(
        value,
        StackSetting::MainDetects(_)
            | StackSetting::CandleView(_)
            | StackSetting::Graphics(_)
            | StackSetting::Labels(_)
            | StackSetting::Orderbook(_)
            | StackSetting::ShowZone(_)
    ) {
        return;
    }
    let kind = ChartTabKind::of(
        false,
        b.chart_specs.iter().any(|s| {
            s.group == group && s.host == host && s.num == num && s.compare_anchor.is_some()
        }),
    );
    let defaults = super::presets::kind_view(&b.layout, kind, None, None, None, None, None);
    b.edit_block(
        group,
        host,
        |entry| {
            let Some(BlockSettings::Chart(block)) = entry.settings.as_mut() else {
                return;
            };
            let Some(tab) = block.tabs.iter_mut().find(|t| t.id == id) else {
                return;
            };
            if let StackSetting::MainDetects(on) = value {
                tab.main_detects = Some(*on);
                return;
            }
            let view = tab.view.get_or_insert(defaults);
            match value {
                StackSetting::CandleView(v) => view.candle_view = *v,
                StackSetting::Graphics(v) => view.chart_graphics = *v,
                StackSetting::Labels(v) => view.chart_labels.as_mut().clone_from(v),
                StackSetting::Orderbook(on) => view.orderbook_enabled = Some(*on),
                StackSetting::ShowZone(on) => view.show_zone = Some(*on),
                _ => {}
            }
        },
        cx,
    );
}

impl ChartTabs {
    /// Check the live queue without leasing Backend on every price change.
    pub(super) fn has_pending_add(&self, cx: &App) -> bool {
        let b = self.backend.read(cx);
        if !b.presets_writable {
            return false;
        }
        let Some(group) = b.presets.groups.get(&self.group) else {
            return false;
        };
        let auto = b.workspace_mode(&self.group) == moon_core::config::WorkspaceMode::AutoTrading;
        if self.host == crate::persistence::chart_persist::FIRST_HOST {
            auto && group.pending_auto_add
        } else {
            let live = if auto {
                &group.live_auto
            } else {
                &group.live_manual
            };
            live.pending_add.contains(&self.host)
        }
    }

    /// Behind a permanent or explicit Main, the existing strip controls remain available.
    pub(super) fn strip_visible(&self) -> bool {
        self.block.as_ref().and_then(|b| b.strip).unwrap_or(true)
    }

    /// Keep incoming open coins accessible in addition to the declared tabs.
    pub(super) fn includes_tab(&self, tab: &Tab) -> bool {
        *tab != Tab::Main || self.block.is_none() || self.definition(tab).is_some()
    }

    /// Look up the exact preset tab rather than the first tab of its kind.
    fn definition(&self, tab: &Tab) -> Option<&ChartTab> {
        let (id, _) = self.bindings.iter().find(|(_, key)| key == tab)?;
        self.block.as_ref()?.tabs.iter().find(|t| t.id == *id)
    }

    /// External opens, rail changes and detects cannot replace a fixed market.
    pub(super) fn main_accepts_external(&self) -> bool {
        self.definition(&Tab::Main)
            .is_none_or(|t| !matches!(t.coin, CoinRef::Fixed(_)))
    }

    /// A fixed or core-scoped Add tab only admits its own source.
    pub(super) fn accepts_detect(&self, num: u32, core: CoreId) -> bool {
        let Some(block) = &self.block else {
            return true;
        };
        numbered(block)
            .find(|(t, n)| t.kind == TabKind::Add && *n == num)
            .is_none_or(|(t, _)| {
                matches!(t.coin, CoinRef::Stack)
                    && !matches!(t.core, CoreRef::Uid(id) if id != core)
            })
    }

    /// Unknown local sets remain identifiable without manufacturing a saved custom spec.
    pub(super) fn missing_set(&self, n: u32, bucket: &ChartBucket, cx: &App) -> Option<u32> {
        let tab = self.definition(&Tab::Custom(n, bucket.clone()))?;
        if self
            .backend
            .read(cx)
            .chart_specs
            .iter()
            .any(|s| s.matches(&self.group, &self.host, n, bucket) && s.custom_coins.is_some())
        {
            return None;
        }
        Some(tab.set.unwrap_or(n.saturating_sub(CUSTOM_NUM_BASE) + 1))
    }

    /// A closed or detached tab cannot remain the selected surface.
    pub(super) fn select_available(&mut self) {
        if self.includes_tab(&self.active)
            && (self.active == Tab::Main || self.active_stack().is_some())
        {
            return;
        }
        self.active = super::strip::strip_tabs(&self.add, &self.custom)
            .map(|(tab, _)| tab)
            .find(|tab| self.includes_tab(tab))
            .unwrap_or(Tab::Main);
    }

    /// Materialize a Main tab on the first opening request when no host declared one.
    pub(super) fn ensure_main(&mut self, cx: &mut Context<Self>) {
        if self.includes_tab(&Tab::Main) {
            return;
        }
        let Some(block) = &mut self.block else { return };
        let mut id = "main".to_owned();
        while block.tabs.iter().any(|t| t.id == id) {
            id.push('1');
        }
        block.tabs.insert(
            0,
            ChartTab {
                id: id.clone(),
                kind: TabKind::Main,
                set: None,
                coin: CoinRef::Stack,
                core: CoreRef::Active,
                view: None,
                main_detects: None,
            },
        );
        self.bindings.push((id, Tab::Main));
        self.save_membership(cx);
    }

    /// Write membership only after a real strip edit.
    fn save_membership(&self, cx: &mut Context<Self>) {
        if let Some(block) = &self.block {
            self.backend.update(cx, |b, cx| {
                b.edit_block(
                    &self.group,
                    &self.host,
                    |entry| entry.settings = Some(BlockSettings::Chart(block.clone())),
                    cx,
                )
            });
        }
    }

    /// Close removes a tab by identity, not every tab of its kind.
    pub(super) fn forget_tab(&mut self, key: &Tab, cx: &mut Context<Self>) {
        let Some(tab) = self.definition(key) else {
            return;
        };
        let id = tab.id.clone();
        if let Some(block) = &mut self.block {
            block.tabs.retain(|t| t.id != id);
            if block.shown.as_ref() == Some(&id) {
                block.shown = None
            }
        }
        self.bindings.retain(|(_, k)| k != key);
        self.save_membership(cx);
    }

    /// A search pick edits the preset only when the tab already stores an explicit coin.
    pub(super) fn choose_coin(&mut self, core: CoreId, coin: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.definition(&self.active) else {
            return;
        };
        if !matches!(tab.coin, CoinRef::Fixed(_)) {
            return;
        }
        let id = tab.id.clone();
        if let Some(tab) = self
            .block
            .as_mut()
            .and_then(|b| b.tabs.iter_mut().find(|t| t.id == id))
        {
            tab.coin = CoinRef::Fixed(coin.to_owned());
            tab.core = CoreRef::Uid(core);
        }
        self.save_membership(cx);
    }

    /// Register a new local set in the entry only when the user explicitly creates it.
    pub(super) fn add_set(&mut self, num: u32, bucket: &ChartBucket, cx: &mut Context<Self>) {
        let Some(block) = &mut self.block else { return };
        if block.tabs.len() >= 16 {
            return;
        }
        let mut id = format!("set{num}");
        while block.tabs.iter().any(|t| t.id == id) {
            id.push('1');
        }
        block.tabs.push(ChartTab {
            id: id.clone(),
            kind: TabKind::Custom,
            set: Some(num),
            coin: CoinRef::Stack,
            core: CoreRef::All,
            view: None,
            main_detects: None,
        });
        self.bindings.push((id, Tab::Custom(num, bucket.clone())));
        self.save_membership(cx);
    }

    /// The open tab is runtime state, excluded from the journal's edited comparison.
    pub(super) fn remember_selection(&self, cx: &mut Context<Self>) {
        let Some(tab) = self.definition(&self.active) else {
            return;
        };
        let b = self.backend.read(cx);
        let Some(block) = chart(b, &self.group, &self.host) else {
            return;
        };
        if block.shown.as_ref() == Some(&tab.id) || Some(block) != self.block.as_ref() {
            return;
        }
        self.backend.update(cx, |b, cx| {
            b.edit_block(
                &self.group,
                &self.host,
                |e| {
                    if let Some(BlockSettings::Chart(block)) = &mut e.settings {
                        block.shown = Some(tab.id.clone());
                    }
                },
                cx,
            )
        });
    }

    /// Apply a new definition once, preserving the identities of existing live stacks.
    pub(super) fn sync_block(&mut self, cx: &mut Context<Self>) {
        let b = self.backend.read(cx);
        let current = chart(b, &self.group, &self.host);
        if self.block.as_ref() == current {
            if current.is_some() && self.host_visible {
                self.follow_coins(cx);
            }
            return;
        }
        let previous = self.block.take();
        self.block = current.cloned();
        self.bindings.clear();
        let Some(block) = self.block.clone() else {
            cx.notify();
            return;
        };
        for (tab, num) in numbered(&block) {
            let Some(key) = self.bind(tab, num, cx) else {
                continue;
            };
            if previous.as_ref().is_none_or(|b| !b.tabs.contains(tab)) {
                self.apply_definition(&key, tab, cx);
            }
            self.bindings.push((tab.id.clone(), key));
        }
        if let Some((_, key)) = self
            .bindings
            .iter()
            .find(|(id, _)| Some(id) == block.shown.as_ref())
            .or_else(|| self.bindings.iter().find(|(_, key)| *key == Tab::Main))
            .or_else(|| self.bindings.first())
        {
            self.active = key.clone();
        }
        self.follow_coins(cx);
        self.sync_inactive_chart_visibility(cx);
        self.publish_host(true, cx);
        cx.notify();
    }

    /// Bind one local tab to the correct numbered bucket, excluding detached windows.
    fn bind(&mut self, tab: &ChartTab, num: u32, cx: &mut Context<Self>) -> Option<Tab> {
        if tab.kind == TabKind::Main {
            return Some(Tab::Main);
        }
        let bucket = match tab.core {
            CoreRef::Uid(id) if tab.kind == TabKind::Add => ChartBucket::Core(id),
            _ => ChartBucket::Shared,
        };
        if self
            .detached
            .iter()
            .any(|(n, b, _)| *n == num && *b == bucket)
        {
            return None;
        }
        let custom = tab.kind == TabKind::Custom;
        if self.add_stack(num, &bucket).is_none() {
            let stack = self.restored_add_stack(num, bucket.clone(), cx);
            if custom {
                self.watch_custom_stack(num, &bucket, &stack, cx);
                self.custom.push((num, bucket.clone(), stack));
            } else {
                self.watch_regular_stack_target(&stack, cx);
                self.add.push((num, bucket.clone(), stack));
            }
        }
        Some(if custom {
            Tab::Custom(num, bucket)
        } else {
            Tab::Add(num, bucket)
        })
    }

    /// Load only the fields the definition owns, without manufacturing an override on disk.
    fn apply_definition(&self, key: &Tab, tab: &ChartTab, cx: &mut Context<Self>) {
        let mut values = Vec::new();
        if let Some(v) = &tab.view {
            values.extend([
                StackSetting::CandleView(v.candle_view),
                StackSetting::Graphics(v.chart_graphics),
                StackSetting::Labels((*v.chart_labels).clone()),
            ]);
            values.extend(v.orderbook_enabled.map(StackSetting::Orderbook));
            values.extend(v.show_zone.map(StackSetting::ShowZone));
        }
        values.extend(tab.main_detects.map(StackSetting::MainDetects));
        match key {
            Tab::Main => self.main.update(cx, |s, c| {
                for value in values {
                    set_stack_setting!(s, c, value);
                }
            }),
            Tab::Add(n, b) | Tab::Custom(n, b) => {
                if let Some(stack) = self.add_stack(*n, b) {
                    stack.update(cx, |s, c| {
                        for value in values {
                            set_stack_setting!(s, c, value);
                        }
                    });
                }
            }
        }
    }

    /// Resolve symbolic coin references from the window snapshot, never a sibling entity lease.
    fn follow_coins(&self, cx: &mut Context<Self>) {
        let Some(block) = self.block.as_ref() else {
            return;
        };
        for tab in &block.tabs {
            if matches!(tab.coin, CoinRef::Stack) {
                continue;
            }
            let Some((_, key)) = self.bindings.iter().find(|(id, _)| *id == tab.id) else {
                continue;
            };
            let b = self.backend.read(cx);
            let active = b.preset_charts.get(&self.group).and_then(|h| h.active());
            let (source, coin) = match &tab.coin {
                CoinRef::Stack => continue,
                CoinRef::Fixed(coin) => (None, coin.clone()),
                CoinRef::Shared => {
                    let Some((core, coin)) = active
                        .map(|p| p.market.clone())
                        .or_else(|| b.main_chart_target(&self.group))
                    else {
                        continue;
                    };
                    (Some(core), coin)
                }
            };
            let core = match tab.core {
                CoreRef::Uid(core) => Some(core),
                CoreRef::Active => b.active_trade_core(&self.group).or(source),
                CoreRef::All => source.or_else(|| b.active_trade_core(&self.group)),
            };
            let Some(core) = core.filter(|id| b.core_belongs_to_group(&self.group, *id)) else {
                continue;
            };
            if coin.is_empty() {
                continue;
            }
            let target = (core, coin);
            match key {
                Tab::Main => {
                    if self.main.read(cx).active_target(cx).as_ref() != Some(&target) {
                        self.main
                            .update(cx, |s, c| s.replace_or_focus(target.0, target.1, c));
                    }
                }
                Tab::Add(n, bucket) | Tab::Custom(n, bucket) => {
                    if let Some(stack) = self.add_stack(*n, bucket)
                        && stack.read(cx).coins(cx).as_slice() != std::slice::from_ref(&target)
                    {
                        stack.update(cx, |s, c| {
                            s.close_all_panes(c);
                            s.add_coin(
                                target.0,
                                &target.1,
                                super::coin_search::MANUAL_COIN_TTL_MS,
                                c,
                            );
                        });
                    }
                }
            }
        }
    }
}
