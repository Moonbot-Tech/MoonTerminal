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
pub(crate) fn chart<'a>(b: &'a Backend, group: &str, host: &str) -> Option<&'a ChartBlock> {
    match b.block(group, host)?.settings.as_ref()? {
        BlockSettings::Chart(block) => Some(block),
        _ => None,
    }
}

/// A legacy strip has its permanent Main tab.
pub(crate) fn has_main(b: &Backend, group: &str, host: &str) -> bool {
    chart(b, group, host).is_none_or(|block| block.tabs.iter().any(|t| t.kind == TabKind::Main))
}

/// The membership limit enforced by the preset blocks codec.
const MAX_TABS: usize = 16;

/// Only numbered tabs name local storage. Small Custom values are one-based indexes.
fn requested_number(tab: &ChartTab) -> Option<u32> {
    let n = tab.set?;
    match tab.kind {
        TabKind::Main => None,
        TabKind::Add => (1..CUSTOM_NUM_BASE).contains(&n).then_some(n),
        TabKind::Custom if n < CUSTOM_NUM_BASE => Some(CUSTOM_NUM_BASE + n.saturating_sub(1)),
        TabKind::Custom => Some(n),
    }
}

/// Reserve explicit addresses before allocating ordinals. Only the first claimant
/// keeps a duplicated number, so later tabs cannot write through its saved record.
pub(crate) fn numbered(block: &ChartBlock) -> impl Iterator<Item = (&ChartTab, u32)> {
    let (mut adds, mut sets) = (0, 0);
    let mut assigned = Vec::new();
    block.tabs.iter().map(move |tab| {
        let ordinal = match tab.kind {
            TabKind::Main => return (tab, 0),
            TabKind::Add => {
                adds += 1;
                adds
            }
            TabKind::Custom => {
                sets += 1;
                CUSTOM_NUM_BASE + sets - 1
            }
        };
        let num = requested_number(tab)
            .filter(|n| !assigned.contains(n))
            .unwrap_or_else(|| {
                let mut n = ordinal;
                while assigned.contains(&n)
                    || block.tabs.iter().any(|t| requested_number(t) == Some(n))
                {
                    n += 1;
                }
                n
            });
        assigned.push(num);
        (tab, num)
    })
}

/// Freeze implicit Add addresses before a membership edit changes their ordinals.
pub(crate) fn pin_add_numbers(block: &mut ChartBlock) {
    let numbers: Vec<_> = numbered(block).map(|(_, n)| n).collect();
    for (tab, number) in block.tabs.iter_mut().zip(numbers) {
        if tab.kind == TabKind::Add {
            tab.set = Some(number);
        }
    }
}

/// A new editor tab must not take over a stack absent from the draft. A loan reserves
/// its number both where it is displayed and where it will return.
pub(crate) fn free_add(
    b: &Backend,
    group: &str,
    host: &str,
    block: &ChartBlock,
    cx: &App,
) -> Option<u32> {
    let mut taken: std::collections::BTreeSet<_> = numbered(block)
        .filter_map(|(tab, n)| (tab.kind == TabKind::Add).then_some(n))
        .collect();
    taken.extend(
        b.chart_specs
            .iter()
            .filter(|s| s.group == group && s.host == host && s.detached.is_some())
            .map(|s| s.num),
    );
    if let Some(hosts) = b.preset_charts.get(group) {
        // The other workspace mode may still own this strip and its coins. It
        // stays outside live() until the dock restores it under the same name.
        let parked = hosts
            .parked
            .iter()
            .filter(|name| *name == host)
            .filter_map(|name| Some((name.as_str(), hosts.by_name.get(name)?)));
        for (name, state) in hosts.live().chain(parked) {
            let Some(view) = state.view.as_ref().and_then(gpui::WeakEntity::upgrade) else {
                continue;
            };
            let strip = view.read(cx);
            for (n, _, stack) in strip.add.iter().chain(&strip.detached) {
                if name == host || stack.read(cx).origin_host == host {
                    taken.insert(*n);
                }
            }
        }
        for (n, _, stack) in hosts.loans.iter().chain(
            hosts
                .waiting
                .iter()
                .flat_map(|t| t.add.iter().chain(&t.detached)),
        ) {
            if stack.read(cx).origin_host == host {
                taken.insert(*n);
            }
        }
    }
    (1..CUSTOM_NUM_BASE).find(|n| !taken.contains(n))
}

/// Main needs a free address when the numbered tab cannot accept this detect.
pub(super) enum DetectRoute {
    Declared(ChartBucket),
    Fallback(ChartBucket),
    Ordinary,
}

/// Resolve declared bindings before a sibling has processed its preset notification.
pub(super) fn detect_bucket(
    b: &Backend,
    group: &str,
    host: &str,
    n: u32,
    core: CoreId,
) -> DetectRoute {
    let Some(block) = chart(b, group, host) else {
        return DetectRoute::Ordinary;
    };
    let mut rejected = None;
    for (tab, num) in numbered(block) {
        if tab.kind != TabKind::Add || num != n {
            continue;
        }
        if matches!(tab.coin, CoinRef::Stack) && !matches!(tab.core, CoreRef::Uid(id) if id != core)
        {
            return DetectRoute::Declared(bucket_for(tab));
        }
        rejected = Some(if bucket_for(tab) == ChartBucket::Core(core) {
            ChartBucket::Shared
        } else {
            ChartBucket::Core(core)
        });
    }
    rejected.map_or(DetectRoute::Ordinary, DetectRoute::Fallback)
}

/// Live declarations reserve numbers even when their host has no stack on this machine.
pub(super) fn declared_sets<'a>(
    b: &'a Backend,
    group: Option<&'a str>,
) -> impl Iterator<Item = u32> + 'a {
    b.presets
        .groups
        .iter()
        .filter(move |(g, _)| group.is_none_or(|owner| owner == g.as_str()))
        .flat_map(|(_, g)| {
            g.live_manual
                .blocks
                .entries
                .values()
                .chain(g.live_auto.blocks.entries.values())
        })
        .chain(b.presets.live_auto.blocks.entries.values())
        .filter_map(|entry| match entry.settings.as_ref()? {
            BlockSettings::Chart(block) => Some(block),
            _ => None,
        })
        .flat_map(numbered)
        .filter_map(|(tab, n)| (tab.kind == TabKind::Custom).then_some(n))
}

/// A bound Add uses its declared core even when global chart splitting is off.
pub(crate) fn bucket_for(tab: &ChartTab) -> ChartBucket {
    match tab.core {
        CoreRef::Uid(id) if tab.kind == TabKind::Add => ChartBucket::Core(id),
        _ => ChartBucket::Shared,
    }
}

/// Resolve one symbolic tab without moving a chart, claiming a target or observing future opens.
pub(super) fn symbolic_market(
    b: &Backend,
    group: &str,
    window: Option<gpui::WindowId>,
    reference: &CoinRef,
    source_core: &CoreRef,
) -> Option<(CoreId, String)> {
    let (source, coin) = match reference {
        CoinRef::Stack => return None,
        CoinRef::Fixed(coin) => (None, coin.clone()),
        CoinRef::Shared => {
            let (core, coin) = b
                .preset_charts
                .get(group)
                .and_then(|h| {
                    h.active_in(window)
                        .filter(|p| h.by_name.get(&p.host).is_some_and(|s| !s.following))
                        .map(|p| p.market.clone())
                })
                .or_else(|| {
                    if let Some(id) = window.filter(|id| b.preset_windows.live.contains_key(id)) {
                        let host = b.main_host_in(group, Some(id))?;
                        let state = b.preset_charts.get(group)?.by_name.get(host)?;
                        return state.target.clone().filter(|_| !state.following);
                    }
                    b.main_chart_target(group)
                })?;
            (Some(core), coin)
        }
    };
    let core = match source_core {
        CoreRef::Uid(core) => Some(*core),
        CoreRef::Active => b.active_trade_core(group).or(source),
        CoreRef::All => source.or_else(|| b.active_trade_core(group)),
    }?;
    (!coin.is_empty() && b.core_belongs_to_group(group, core)).then_some((core, coin))
}

/// A custom set only follows comparison defaults while an anchor lock is present.
fn profile_kind(
    specs: &[crate::persistence::chart_persist::ChartTabSpec],
    group: Option<&str>,
    host: &str,
    num: u32,
    bucket: &ChartBucket,
) -> ChartTabKind {
    group
        .and_then(|g| specs.iter().find(|s| s.matches(g, host, num, bucket)))
        .map_or(ChartTabKind::Main, super::apply_all::spec_kind)
}

/// The inspector and the stack must observe the same record, including legacy addresses.
pub(crate) fn view_spec<'a>(
    b: &'a Backend,
    group: &str,
    host: &str,
    num: u32,
    bucket: &ChartBucket,
) -> Option<&'a crate::persistence::chart_persist::ChartTabSpec> {
    b.chart_specs
        .iter()
        .find(|s| s.matches(group, host, num, bucket))
}

/// A pending comparison has no record on the new strip. Its set number belongs to
/// the group, so the preview and inspector must both look up the original owner.
pub(crate) fn comparison_spec<'a>(
    b: &'a Backend,
    group: &str,
    num: u32,
    bucket: &ChartBucket,
) -> Option<&'a crate::persistence::chart_persist::ChartTabSpec> {
    b.chart_specs.iter().find(|s| {
        s.group == group && s.num == num && s.bucket() == *bucket && s.custom_coins.is_some()
    })
}

/// Resolve a matching tab's stored presentation over the current defaults of its live stack.
pub(crate) fn inherited_view(
    b: &Backend,
    group: &str,
    host: &str,
    num: u32,
    bucket: &ChartBucket,
    stack: Option<ChartTabKind>,
) -> (
    moon_core::config::presets::sections::chart_view::KindView,
    Option<bool>,
) {
    let spec = view_spec(b, group, host, num, bucket);
    let kind =
        stack.unwrap_or_else(|| spec.map_or(ChartTabKind::Main, super::apply_all::spec_kind));
    let view = super::presets::kind_view(
        &b.layout,
        kind,
        spec.and_then(|s| s.candle_view),
        spec.and_then(|s| s.chart_graphics),
        spec.and_then(|s| s.chart_labels.clone()),
        spec.and_then(|s| s.orderbook_enabled),
        spec.and_then(|s| s.show_zone),
    );
    (view, spec.and_then(|s| s.main_detects))
}

/// A symbolic display must not overwrite the saved set it temporarily covers.
pub(super) fn stores_coins(b: &Backend, group: &str, host: &str, n: u32) -> bool {
    chart(b, group, host).is_none_or(|block| {
        numbered(block).all(|(tab, num)| num != n || matches!(tab.coin, CoinRef::Stack))
    })
}

/// Only a preset tab has an id to store with its spec.
pub(super) fn tab_id(b: &Backend, group: &str, host: &str, n: u32) -> Option<String> {
    let (tab, _) = numbered(chart(b, group, host)?).find(|(_, num)| *num == n)?;
    Some(tab.id.clone())
}

/// Clear each stored layer in place so a shared AUTO view stays shared.
pub(super) fn clear_views(
    b: &mut Backend,
    targets: super::apply_all::KindTargets,
    slots: &[super::common::GlobalSlot],
    cx: &mut Context<Backend>,
) {
    use super::common::GlobalSlot;
    if !b.presets_writable {
        return;
    }
    let mut changed = false;
    let mut clear =
        |group: Option<&str>,
         blocks: &mut moon_core::config::presets::sections::blocks::BlocksSection| {
            for (name, entry) in &mut blocks.entries {
                let Some(BlockSettings::Chart(block)) = entry.settings.as_mut() else {
                    continue;
                };
                let numbers: Vec<_> = numbered(block).map(|(_, n)| n).collect();
                for (tab, num) in block.tabs.iter_mut().zip(numbers) {
                    let bucket = bucket_for(tab);
                    let Some(view) = &mut tab.view else {
                        continue;
                    };
                    let kind = profile_kind(&b.chart_specs, group, name, num, &bucket);
                    if !targets.has(kind) {
                        continue;
                    }
                    let defaults = super::presets::kind_view(
                        &b.layout,
                        kind,
                        None,
                        None,
                        None,
                        view.orderbook_enabled,
                        view.show_zone,
                    );
                    for slot in slots {
                        match slot {
                            GlobalSlot::CandleView => view.candle_view = defaults.candle_view,
                            GlobalSlot::Graphics => view.chart_graphics = defaults.chart_graphics,
                            GlobalSlot::Labels => {
                                view.chart_labels.clone_from(&defaults.chart_labels)
                            }
                        }
                    }
                    changed = true;
                }
            }
        };
    for (group, local) in &mut b.presets.groups {
        clear(Some(group), &mut local.live_manual.blocks);
        clear(Some(group), &mut local.live_auto.blocks);
    }
    clear(None, &mut b.presets.live_auto.blocks);
    if changed {
        b.presets.invalidate_rows();
        b.presets_dirty = true;
        cx.notify();
    }
}

/// Copy only the field that the popup changed. Opening a tab never materializes its defaults.
pub(super) fn remember_setting(
    b: &mut Backend,
    group: &str,
    host: &str,
    num: u32,
    current: &moon_core::config::presets::sections::chart_view::KindView,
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
            let view = tab.view.get_or_insert_with(|| current.clone());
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
        *tab != Tab::Main
            || self.block.is_none()
            || self.runtime_main
            || self.definition(tab).is_some()
    }

    /// Look up the exact preset tab rather than the first tab of its kind.
    pub(super) fn definition(&self, tab: &Tab) -> Option<&ChartTab> {
        let (id, _) = self.bindings.iter().find(|(_, key)| key == tab)?;
        self.block.as_ref()?.tabs.iter().find(|t| t.id == *id)
    }

    /// External opens, rail changes and detects cannot replace a fixed market.
    pub(super) fn main_accepts_external(&self) -> bool {
        self.definition(&Tab::Main)
            .is_none_or(|t| !matches!(t.coin, CoinRef::Fixed(_)))
    }

    /// A follower cannot supply the source for another follower.
    pub(super) fn follows_active(&self) -> bool {
        self.definition(&self.active)
            .is_some_and(|tab| matches!(tab.coin, CoinRef::Shared))
    }

    /// Unknown local sets remain identifiable without manufacturing a saved custom spec.
    pub(super) fn missing_set(&self, n: u32, bucket: &ChartBucket, cx: &App) -> Option<u32> {
        let tab = self.definition(&Tab::Custom(n, bucket.clone()))?;
        if self.backend.read(cx).chart_specs.iter().any(|s| {
            s.matches(&self.group, self.stack_origin(n, bucket, cx), n, bucket)
                && s.custom_coins.is_some()
        }) {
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

    /// Retire the unsaved slot on every close path, including expiry and Escape.
    pub(super) fn retire_empty_main(&mut self, cx: &mut Context<Self>) {
        if self.runtime_main && self.main.read(cx).chart_panels().next().is_none() {
            self.runtime_main = false;
            self.select_available();
            self.sync_inactive_chart_visibility(cx);
            self.sync_main_chart_target(cx);
            cx.notify();
        }
    }

    /// Materialize a Main tab on the first opening request when no host declared one.
    pub(super) fn ensure_main(&mut self, cx: &mut Context<Self>) {
        if self.includes_tab(&Tab::Main) {
            return;
        }
        let Some(block) = &mut self.block else { return };
        if block.tabs.len() >= MAX_TABS {
            // Keep the opened coin accessible without invalidating the saved block.
            self.runtime_main = true;
            return;
        }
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

    /// Remove only the closed tab and preserve each surviving Add's detect address.
    pub(super) fn forget_tab(&mut self, key: &Tab, cx: &mut Context<Self>) {
        let Some(tab) = self.definition(key) else {
            return;
        };
        let id = tab.id.clone();
        if let Some(block) = &mut self.block {
            if matches!(key, Tab::Add(..)) {
                pin_add_numbers(block);
            }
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
        if block.tabs.len() >= MAX_TABS {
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

    /// The first explicit block replaces the older strip's implicit Adds. Later edits
    /// retire only prior bindings. A followed display is not a user-opened market.
    fn retire_removed_adds(&mut self, old: Option<&[(String, Tab)]>, cx: &App) {
        self.add.retain(|(n, bucket, stack)| {
            let key = Tab::Add(*n, bucket.clone());
            if old.is_some_and(|prior| !prior.iter().any(|(_, tab)| *tab == key))
                || self.bindings.iter().any(|(_, tab)| *tab == key)
            {
                return true;
            }
            let stack = stack.read(cx);
            let followed = self
                .followed
                .iter()
                .find(|(tab, _)| tab == &key)
                .map(|(_, market)| market);
            stack.origin_host != self.host
                || stack
                    .coins(cx)
                    .iter()
                    .any(|market| Some(market) != followed)
        });
    }

    /// Preserve ordinary and populated stacks while following a changed selected binding.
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
        self.runtime_main = self.block.as_ref().is_some_and(|block| {
            (self.runtime_main || block.tabs.len() >= MAX_TABS)
                && !block.tabs.iter().any(|tab| tab.kind == TabKind::Main)
                && self
                    .main
                    .read(cx)
                    .chart_panels()
                    .filter_map(|p| p.read(cx).active_target())
                    .any(|market| {
                        !self
                            .followed
                            .iter()
                            .any(|(key, display)| *key == Tab::Main && *display == market)
                    })
        });
        self.resume_sets(cx);
        let prior = std::mem::take(&mut self.bindings);
        let Some(block) = self.block.clone() else {
            self.reoffer_loans(cx);
            self.followed.clear();
            cx.notify();
            return;
        };
        for (tab, num) in numbered(&block) {
            let key = self.bind(tab, num, cx);
            if previous.as_ref().is_none_or(|b| !b.tabs.contains(tab)) {
                self.apply_definition(&key, tab, cx);
            }
            self.bindings.push((tab.id.clone(), key));
        }
        self.retire_removed_adds(previous.as_ref().map(|_| prior.as_slice()), cx);
        self.reoffer_loans(cx);
        let keep = previous
            .as_ref()
            .is_some_and(|old| old.shown == block.shown)
            && block.shown.as_ref().is_none_or(|id| {
                prior.iter().find(|(name, _)| name == id)
                    == self.bindings.iter().find(|(name, _)| name == id)
            })
            && self.includes_tab(&self.active)
            && (self.active == Tab::Main || self.active_stack().is_some());
        if !keep
            && let Some((_, key)) = self
                .bindings
                .iter()
                .filter(|(_, key)| match key {
                    Tab::Add(n, b) | Tab::Custom(n, b) => self.add_stack(*n, b).is_some(),
                    Tab::Main => true,
                })
                .find(|(id, _)| Some(id) == block.shown.as_ref())
                .or_else(|| self.bindings.iter().find(|(_, key)| *key == Tab::Main))
                .or_else(|| self.bindings.first())
        {
            self.active = key.clone();
        }
        self.select_available();
        self.follow_coins(cx);
        self.sync_inactive_chart_visibility(cx);
        self.publish_host(true, cx);
        cx.notify();
    }

    /// Keep a detached tab bound to its definition without opening a second copy.
    fn bind(&mut self, tab: &ChartTab, num: u32, cx: &mut Context<Self>) -> Tab {
        if tab.kind == TabKind::Main {
            return Tab::Main;
        }
        let bucket = bucket_for(tab);
        let custom = tab.kind == TabKind::Custom;
        if !custom
            && let Some(i) = self.add.iter().position(|(n, b, s)| {
                *n == num && *b == bucket && s.read(cx).origin_host != self.host
            })
        {
            let loan = self.add.remove(i);
            self.park_loan(loan, cx);
        }
        if self.add_stack(num, &bucket).is_none()
            && !(custom
                && self
                    .backend
                    .read(cx)
                    .preset_charts
                    .get(&self.group)
                    .is_some_and(|h| h.has_set(&self.host, num, &bucket)))
            && self.detached_slot(&self.host, num, &bucket, cx).is_none()
            && !crate::shell::presets::windows::held_chart(
                self.backend.read(cx),
                &self.group,
                &self.host,
                num,
                &bucket,
            )
            && !self
                .backend
                .read(cx)
                .chart_specs
                .iter()
                .any(|s| s.matches(&self.group, &self.host, num, &bucket) && s.detached.is_some())
        {
            let stack = self.restored_add_stack(num, bucket.clone(), cx);
            if custom {
                stack.update(cx, |s, _| s.symbolic = !matches!(tab.coin, CoinRef::Stack));
                self.watch_custom_stack(num, &bucket, &stack, cx);
                self.custom.push((num, bucket.clone(), stack));
            } else {
                self.watch_regular_stack_target(&stack, cx);
                self.add.push((num, bucket.clone(), stack));
            }
        }
        if custom {
            Tab::Custom(num, bucket)
        } else {
            Tab::Add(num, bucket)
        }
    }

    /// A loan can arrive after binding, when neither the view nor the selection could apply.
    pub(super) fn restore_binding(&mut self, key: Tab, cx: &mut Context<Self>) {
        let Some(tab) = self.definition(&key) else {
            return;
        };
        self.apply_definition(&key, tab, cx);
        if self.block.as_ref().and_then(|b| b.shown.as_ref()) == Some(&tab.id) {
            self.active = key;
        }
    }

    /// Load only the fields the definition owns, without manufacturing an override on disk.
    pub(super) fn apply_definition(&self, key: &Tab, tab: &ChartTab, cx: &mut Context<Self>) {
        let mut values = tab
            .view
            .as_ref()
            .map(super::presets::kind_settings)
            .unwrap_or_default();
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

    /// Detached tabs and lent sets remain bound to the strip that opened them.
    pub(super) fn bound_stack(
        &self,
        n: u32,
        bucket: &ChartBucket,
        cx: &App,
    ) -> Option<gpui::Entity<super::AddChartStack>> {
        self.add
            .iter()
            .chain(&self.custom)
            .chain(&self.detached)
            .find(|(num, b, s)| *num == n && b == bucket && s.read(cx).origin_host == self.host)
            .map(|s| s.2.clone())
    }

    /// Restore the original set before observers may persist changes to an ordinary stack.
    pub(super) fn resume_sets(&self, cx: &mut Context<Self>) {
        for (num, bucket, stack) in self.custom.iter().chain(&self.detached) {
            let b = self.backend.read(cx);
            let origin = &stack.read(cx).origin_host;
            let symbolic = *origin == self.host
                && !stores_coins(b, &self.group, origin, *num)
                && b.preset_charts
                    .get(&self.group)
                    .is_some_and(|h| h.has_set(origin, *num, bucket));
            if stack.read(cx).symbolic == symbolic {
                continue;
            }
            let saved = b
                .chart_specs
                .iter()
                .find(|s| s.matches(&self.group, origin, *num, bucket) && s.custom_coins.is_some())
                .cloned();
            stack.update(cx, |s, c| {
                s.symbolic = symbolic;
                s.close_all_panes(c);
                if !symbolic && let Some(spec) = saved {
                    for (id, coin) in spec.custom_coins.into_iter().flatten() {
                        s.add_coin(id, &coin, super::coin_search::MANUAL_COIN_TTL_MS, c);
                    }
                    s.pin_all(c);
                    s.restore_compare(spec.compare_anchor, spec.compare_orderbook_only, c);
                }
            });
        }
    }

    /// Resolve symbolic coin references from the window snapshot, never a sibling entity lease.
    pub(super) fn follow_coins(&mut self, cx: &mut Context<Self>) {
        let Some(block) = self.block.as_ref() else {
            return;
        };
        let symbolic: Vec<_> = block
            .tabs
            .iter()
            .filter(|t| !matches!(t.coin, CoinRef::Stack))
            .map(|t| (&t.id, &t.coin, &t.core))
            .filter_map(|(id, coin, core)| {
                self.bindings
                    .iter()
                    .find(|(i, _)| i == id)
                    .map(|(_, key)| (key.clone(), coin.clone(), core.clone()))
            })
            .collect();
        self.followed
            .retain(|(key, _)| symbolic.iter().any(|(k, _, _)| k == key));
        for (key, reference, source_core) in symbolic {
            let b = self.backend.read(cx);
            let Some(target) = symbolic_market(
                b,
                &self.group,
                Some(self.window_handle.window_id()),
                &reference,
                &source_core,
            ) else {
                continue;
            };
            if !self.preserve_displaced(&key, &target, cx) {
                continue;
            }
            match &key {
                Tab::Main => {
                    if self.main.read(cx).active_target(cx).as_ref() != Some(&target) {
                        self.main
                            .update(cx, |s, c| s.replace_or_focus(target.0, target.1, c));
                    }
                }
                Tab::Add(n, bucket) | Tab::Custom(n, bucket) => {
                    if let Some(stack) = self.bound_stack(*n, bucket, cx)
                        && (stack.read(cx).coins(cx).as_slice() != std::slice::from_ref(&target)
                            || matches!(key, Tab::Custom(..)) && !stack.read(cx).symbolic)
                    {
                        stack.update(cx, |s, c| {
                            s.symbolic = matches!(key, Tab::Custom(..));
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
