//! Ordered chart blocks in a group window and their independently published state.

use std::collections::HashMap;

use gpui::{App, Context, Entity, WeakEntity};
use moon_core::config::ChartBucket;
use moon_core::session::CoreId;

use super::{AddChartStack, CUSTOM_NUM_BASE, ChartTabs, Tab, active::ActiveChart};
use crate::{
    Backend,
    backend::TabCharts,
    hotkeys::{ExitScope, WindowTarget},
};

type Market = (CoreId, String);
type Stack = (u32, ChartBucket, Entity<AddChartStack>);

/// The strip publishes a snapshot so readers never lease a strip during its own update.
#[derive(Default)]
pub(crate) struct HostState {
    pub view: Option<WeakEntity<ChartTabs>>,
    pub visible: bool,
    /// Includes anchored comparisons, which can lead the header like Main.
    pub numbered: bool,
    pub shared: bool,
    pub following: bool,
    pub custom: Vec<u32>,
    pub target: Option<Market>,
    pub tab: Option<TabCharts>,
    pub panes: Vec<ActiveChart>,
    pub open: Vec<Market>,
    pub books: Vec<Market>,
    pub numbers: Vec<u32>,
}

/// An explicit empty dock differs from a window under construction.
#[derive(Default)]
pub(crate) struct ChartHosts {
    pub order: Vec<String>,
    pub ordered: bool,
    pub parked: Vec<String>,
    /// A v1 manual dock may retain a strip outside its layout.
    pub legacy_hidden: bool,
    /// Only a visible docked book can expose the retained strip's coin.
    pub visible_book: Option<WeakEntity<crate::panels::ExchangeBooksPanel>>,
    pub by_name: HashMap<String, HostState>,
    pub rested: Option<ActiveChart>,
    pub revision: u64,
    next_custom: u32,
    cursors: HashMap<CoreId, u64>,
    multiple_visible: bool,
    waiting: Vec<Transfer>,
    /// The stack can outlive its strip through a detached window or a pending transfer.
    sets: HashMap<(String, u32, ChartBucket), WeakEntity<AddChartStack>>,
}

impl ChartHosts {
    /// Resolve a live member without retaining a parked panel.
    pub(crate) fn named(&self, name: &str) -> Option<Entity<ChartTabs>> {
        self.live()
            .find(|(n, _)| *n == name)?
            .1
            .view
            .as_ref()?
            .upgrade()
    }

    /// A parked owner remains responsible for its sets even though it cannot receive keys.
    pub(super) fn owns_strip(&self, name: &str) -> bool {
        self.parked.iter().any(|n| n == name) || self.named(name).is_some()
    }

    /// Keep a weak address across strip reconstruction without prolonging a closed tab's life.
    pub(super) fn track_set(
        &mut self,
        origin: &str,
        num: u32,
        bucket: &ChartBucket,
        stack: &Entity<AddChartStack>,
    ) {
        self.sets.retain(|_, stack| stack.upgrade().is_some());
        self.sets
            .insert((origin.to_owned(), num, bucket.clone()), stack.downgrade());
    }

    /// Restoration and preset binding must both wait for a live set to return.
    pub(super) fn has_set(&self, origin: &str, num: u32, bucket: &ChartBucket) -> bool {
        self.sets
            .get(&(origin.to_owned(), num, bucket.clone()))
            .and_then(WeakEntity::upgrade)
            .is_some()
    }

    /// The first docked strip serves legacy consumers.
    pub(crate) fn upgrade(&self) -> Option<Entity<ChartTabs>> {
        self.first_weak()?.upgrade()
    }

    /// Keep a deferred caller from extending a closing window's lifetime.
    pub(crate) fn first_weak(&self) -> Option<WeakEntity<ChartTabs>> {
        self.live().next()?.1.view.clone()
    }

    /// Dock order is independent of construction and observer order.
    pub(crate) fn live(&self) -> impl Iterator<Item = (&str, &HostState)> {
        self.order.iter().filter_map(|name| {
            let state = self.by_name.get(name)?;
            state.view.as_ref()?.upgrade()?;
            Some((name.as_str(), state))
        })
    }

    /// Covered and parked strips cannot provide a window command target.
    pub(crate) fn visible_panes(&self) -> impl Iterator<Item = &ActiveChart> {
        self.live()
            .filter(|(_, s)| s.visible)
            .flat_map(|(_, s)| &s.panes)
    }

    /// A remembered identity suppresses fallback even if the pane is no longer visible.
    pub(crate) fn active(&self) -> Option<&ActiveChart> {
        let mut panes = self.visible_panes();
        if let Some(last) = &self.rested {
            return panes.find(|p| p.same(last));
        }
        let first = panes.next()?;
        panes.next().is_none().then_some(first)
    }

    /// With multiple hosts, count visible panes even if just one host is uncovered.
    pub(crate) fn window_target(&self) -> (WindowTarget, ExitScope) {
        let mut panes = self.visible_panes();
        match (panes.next(), panes.next()) {
            (None, _) if self.live().nth(1).is_some() && self.live().all(|(_, s)| !s.visible) => {
                (WindowTarget::NoChart, ExitScope::Covered)
            }
            (None, _) => (WindowTarget::NoChart, ExitScope::Workspace),
            (Some(pane), None) => {
                let scope = if self
                    .by_name
                    .get(&pane.host)
                    .is_some_and(|s| s.tab.is_some())
                {
                    ExitScope::Independent
                } else {
                    ExitScope::Workspace
                };
                (WindowTarget::Market(pane.market.clone()), scope)
            }
            _ => (WindowTarget::SeveralCharts, ExitScope::Workspace),
        }
    }

    /// A window held in transit already has its own live OS surface.
    pub(super) fn holds_detached(
        &self,
        owner: &str,
        n: u32,
        bucket: &ChartBucket,
        cx: &App,
    ) -> bool {
        self.waiting
            .iter()
            .flat_map(|t| &t.detached)
            .any(|(num, b, s)| *num == n && b == bucket && s.read(cx).origin_host == owner)
    }

    /// Waiting charts can outlive an empty dock whose order is already up to date.
    pub(crate) fn ready(&self) -> bool {
        !self.waiting.is_empty() && self.live().next().is_some()
    }

    /// The accent is window-wide. Redraw it without invalidating the data of every chart.
    pub(crate) fn refresh_mark(
        &mut self,
        window: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<Backend>,
    ) {
        let multiple = self
            .live()
            .filter(|(_, s)| s.visible)
            .flat_map(|(_, s)| &s.panes)
            .nth(1)
            .is_some();
        if std::mem::replace(&mut self.multiple_visible, multiple) != multiple
            && self.rested.is_some()
            && let Some(window) = window
        {
            cx.defer(move |app| {
                let _ = window.update(app, |_, window, _| window.refresh());
            });
        }
    }

    /// Keep the window watermark independent of observer order and panel lifetime.
    pub(super) fn advance(&mut self, core: CoreId, seq: u64) {
        let seen = self.cursors.entry(core).or_default();
        *seen = (*seen).max(seq);
    }

    /// Keep first occurrence order, including when two hosts show the same coin.
    pub(crate) fn merged(&self, books: bool) -> Vec<Market> {
        let mut seen = std::collections::HashSet::new();
        self.live()
            .flat_map(|(_, s)| if books { &s.books } else { &s.open })
            .filter(|key| seen.insert(*key))
            .cloned()
            .collect()
    }

    /// Drop references as soon as the dock discards its last handle.
    pub(crate) fn prune(&mut self) {
        self.by_name
            .retain(|_, state| state.view.as_ref().and_then(WeakEntity::upgrade).is_some());
    }

    /// Keep a removed strip alive until the deferred transfer can safely update it.
    pub(crate) fn reorder(
        &mut self,
        ordered: &[String],
        parked: &[String],
    ) -> Vec<Entity<ChartTabs>> {
        let removed = self
            .order
            .iter()
            .chain(&self.parked)
            .filter(|name| !ordered.contains(name) && !parked.contains(name))
            .filter_map(|name| self.by_name.get(name)?.view.as_ref()?.upgrade())
            .collect();
        self.order = ordered.to_vec();
        self.parked = parked.to_vec();
        self.ordered = true;
        self.revision = self.revision.wrapping_add(1);
        removed
    }
}

impl ChartTabs {
    /// Reserve a custom number across all hosts, ignoring Add tabs even when detached.
    pub(super) fn issue_custom(&self, cx: &mut Context<Self>) -> Option<u32> {
        self.backend.update(cx, |b, _| {
            let taken = || {
                b.chart_specs
                    .iter()
                    .filter(|s| s.group == self.group)
                    .map(|s| s.num)
                    .chain(super::blocks::declared_sets(b, &self.group))
                    .chain(
                        b.preset_charts
                            .get(&self.group)
                            .into_iter()
                            .flat_map(|hosts| hosts.by_name.values())
                            .flat_map(|s| s.custom.iter().copied()),
                    )
                    .chain(self.custom.iter().chain(&self.detached).map(|s| s.0))
                    .chain(self.bindings.iter().filter_map(|(_, key)| match key {
                        Tab::Custom(num, _) => Some(*num),
                        _ => None,
                    }))
                    .filter(|&n| n >= CUSTOM_NUM_BASE)
            };
            let next = taken().max().unwrap_or(CUSTOM_NUM_BASE - 1).checked_add(1);
            let floor = b
                .preset_charts
                .get(&self.group)
                .map_or(0, |h| h.next_custom);
            let num = match next.map(|n| n.max(floor)) {
                Some(n) if n < u32::MAX => n,
                _ => {
                    // Legacy storage can contain an extreme address. Only on
                    // overflow look for a gap among the reserved numbers.
                    let used: std::collections::HashSet<_> = taken().collect();
                    (CUSTOM_NUM_BASE..u32::MAX).find(|n| !used.contains(n))?
                }
            };
            let hosts = b.preset_charts.entry(self.group.clone()).or_default();
            hosts.next_custom = num + 1;
            Some(num)
        })
    }

    /// Register before restoring stacks so each publication already has an address.
    pub(super) fn register_host(&mut self, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let open = self
            .main
            .read(cx)
            .chart_panels()
            .filter_map(|p| p.read(cx).active_target())
            .collect();
        self.backend.update(cx, |b, _| {
            let hosts = b.preset_charts.entry(self.group.clone()).or_default();
            hosts.prune();
            self.add_seq.clone_from(&hosts.cursors);
            if !hosts.ordered && !hosts.order.contains(&self.host) {
                hosts.order.push(self.host.clone());
            }
            hosts.by_name.insert(
                self.host.clone(),
                HostState {
                    view: Some(view),
                    visible: true,
                    open,
                    ..Default::default()
                },
            );
        });
        let id = cx.entity_id();
        cx.on_release(move |this, cx| {
            // The dock can replace this name before the release callback runs.
            let main: Vec<_> = this
                .main
                .read(cx)
                .chart_panels()
                .filter_map(|p| p.read(cx).active_target())
                .collect();
            this.backend.clone().update(cx, |b, c| {
                let Some(hosts) = b.preset_charts.get_mut(&this.group) else {
                    return;
                };
                if hosts
                    .by_name
                    .get(&this.host)
                    .and_then(|s| s.view.as_ref())
                    .is_some_and(|v| v.entity_id() == id)
                {
                    hosts.by_name.remove(&this.host);
                }
                if !b.quitting
                    && b.group_windows
                        .get(&this.group)
                        .is_some_and(|window| window.window_id() == this.window_handle.window_id())
                    && (!main.is_empty()
                        || !this.add.is_empty()
                        || !this.custom.is_empty()
                        || !this.detached.is_empty())
                {
                    hosts.waiting.push(this.transfer(main));
                    let group = this.group.clone();
                    let backend = c.entity();
                    c.defer(move |app| handover(&backend, &group, Vec::new(), app));
                }
                hosts.refresh_mark(b.group_windows.get(&this.group).copied().map(Into::into), c);
                b.refresh_chart_window(&this.group, true);
            });
        })
        .detach();
    }

    /// Taking stacks once makes a later release of a parked entity a no-op.
    fn transfer(&mut self, mut main: Vec<Market>) -> Transfer {
        // Only the symbolic display belongs to the definition. Keep any user opens.
        if let Some((_, display)) = self.followed.iter().find(|(key, _)| *key == Tab::Main) {
            main.retain(|market| market != display);
        }
        Transfer {
            from: self.host.clone(),
            main,
            add: std::mem::take(&mut self.add),
            custom: std::mem::take(&mut self.custom),
            detached: std::mem::take(&mut self.detached),
            cursors: self.add_seq.clone(),
        }
    }

    /// Ignore presses and detects already handled while this strip was absent.
    pub(super) fn resume(&mut self, b: &Backend) {
        self.last_super_zoom_rev = b.super_zoom_rev;
        self.last_switch_charts_rev = b.switch_charts_rev;
        self.last_close_all_charts_rev = b.close_all_charts_rev;
        self.last_center_chart_rev = b.center_chart_rev;
        self.last_close_active_chart_rev = b.close_active_chart_rev;
        self.last_market_switch_seq = b.market_switch_seq();
        self.last_x_sync_rev = b.chart_x_sync_rev;
        if let Some(hosts) = b.preset_charts.get(&self.group) {
            self.add_seq.clone_from(&hosts.cursors);
        }
    }

    /// A parked panel is not a consumer of requests or detects.
    pub(super) fn docked(&self, cx: &App) -> bool {
        self.backend
            .read(cx)
            .preset_charts
            .get(&self.group)
            .is_some_and(|h| h.order.contains(&self.host))
    }

    /// Use the same selection for opens, rail changes and untargeted detects.
    pub(super) fn owns_main(&self, cx: &App) -> bool {
        self.backend.read(cx).main_host(&self.group) == Some(&self.host)
    }

    /// Multiple hosts consume a numbered detect exactly once.
    pub(super) fn multiple_hosts(&self, cx: &App) -> bool {
        self.backend
            .read(cx)
            .preset_charts
            .get(&self.group)
            .is_some_and(|h| h.live().nth(1).is_some())
    }

    /// A matching tab takes precedence over the window's default destination.
    pub(super) fn owns_detect(&self, n: u32, core: CoreId, cx: &App) -> bool {
        let b = self.backend.read(cx);
        let Some(hosts) = b.preset_charts.get(&self.group) else {
            return false;
        };
        let owner = hosts
            .live()
            .find(|(name, s)| {
                use super::blocks::DetectRoute;
                match super::blocks::detect_bucket(b, &self.group, name, n, core) {
                    DetectRoute::Declared(_) => true,
                    DetectRoute::Fallback(_) => false,
                    DetectRoute::Ordinary => s.numbers.contains(&n),
                }
            })
            .map(|(name, _)| name)
            .or_else(|| b.main_host(&self.group));
        owner == Some(&self.host)
    }

    /// Apply All walks other strips directly, never re-entering this entity.
    pub(super) fn peer_strips(&self, cx: &App) -> Vec<Entity<Self>> {
        self.backend
            .read(cx)
            .preset_charts
            .get(&self.group)
            .into_iter()
            .flat_map(ChartHosts::live)
            .filter(|(name, _)| *name != self.host)
            .filter_map(|(_, state)| state.view.as_ref()?.upgrade())
            .collect()
    }

    /// Publish this host alone and then refresh the derived window answers.
    pub(super) fn publish_host(&self, initial: bool, cx: &mut Context<Self>) {
        let keys = self.screen_target(cx);
        let leads = self.leads_header(cx);
        let books = (!leads).then(|| self.books_coin(cx)).flatten();
        let panes = self.visible_panes(cx);
        let id = cx.entity_id();
        let numbers = self
            .add
            .iter()
            .chain(
                self.detached
                    .iter()
                    .filter(|s| s.2.read(cx).origin_host == self.host),
            )
            .map(|s| s.0)
            .collect();
        self.backend.update(cx, |b, bcx| {
            let Some(hosts) = b.preset_charts.get_mut(&self.group) else {
                return;
            };
            let Some(state) = hosts.by_name.get_mut(&self.host) else {
                return;
            };
            if state.view.as_ref().map(|v| v.entity_id()) != Some(id) {
                return;
            }
            let changed = state.visible != self.host_visible
                || state.panes.len() != panes.len()
                || !state.panes.iter().zip(&panes).all(|(a, b)| a.same(b));
            state.shared = self.block.as_ref().is_some_and(|block| {
                block.tabs.iter().any(|tab| {
                    matches!(
                        tab.coin,
                        moon_core::config::presets::sections::blocks::CoinRef::Shared
                    )
                })
            });
            state.following = self.follows_active();
            state.custom = self
                .custom
                .iter()
                .chain(&self.detached)
                .filter_map(|s| (s.0 >= CUSTOM_NUM_BASE).then_some(s.0))
                .collect();
            state.visible = self.host_visible;
            state.numbered = self.active != Tab::Main;
            state.panes = panes;
            state.numbers = numbers;
            if leads {
                state.target = keys.market();
                state.tab = None;
            } else {
                state.tab = Some(TabCharts { keys, books });
            }
            if changed {
                hosts.refresh_mark(
                    b.group_windows.get(&self.group).copied().map(Into::into),
                    bcx,
                );
            }
            if changed && hosts.live().any(|(_, state)| state.shared) {
                bcx.notify();
            }
            b.refresh_chart_window(&self.group, initial);
        });
        self.sync_chart_books(cx);
    }
}

/// Open charts of a removed strip. Main is rebuilt by market so its observers belong to the
/// receiver. Numbered stacks move intact with their timers, pins and comparison anchors.
struct Transfer {
    from: String,
    main: Vec<Market>,
    add: Vec<Stack>,
    custom: Vec<Stack>,
    detached: Vec<Stack>,
    cursors: HashMap<CoreId, u64>,
}

/// Park the charts, never the trading targets. Deferred to avoid a nested Backend update.
pub(crate) fn handover(
    backend: &Entity<Backend>,
    group: &str,
    removed: Vec<Entity<ChartTabs>>,
    cx: &mut App,
) {
    let transfers: Vec<_> = removed
        .into_iter()
        .filter_map(|view| {
            let tabs = view.read(cx);
            if tabs.docked(cx)
                || backend
                    .read(cx)
                    .preset_charts
                    .get(group)
                    .is_some_and(|hosts| hosts.parked.contains(&tabs.host))
            {
                return None;
            }
            Some(view.update(cx, |tabs, cx| {
                let visible = tabs.host_visible;
                tabs.host_visible = false;
                tabs.sync_inactive_chart_visibility(cx);
                tabs.host_visible = visible;
                tabs.active = Tab::Main;
                tabs.bindings.clear();
                tabs.block = None;
                tabs.parked = true;
                let markets = tabs.main.update(cx, |stack, cx| stack.take_markets(cx));
                let transfer = tabs.transfer(markets);
                tabs.followed.clear();
                transfer
            }))
        })
        .collect();
    let next = backend.update(cx, |b, _| {
        let main = b.main_host(group).map(str::to_owned);
        let hosts = b.preset_charts.get_mut(group)?;
        hosts.waiting.extend(transfers);
        let view = hosts.named(&main?)?;
        Some((view, std::mem::take(&mut hosts.waiting)))
    });
    if let Some((view, transfers)) = next {
        view.update(cx, |tabs, cx| {
            let moved = !transfers.is_empty();
            for transfer in transfers {
                tabs.receive(transfer, cx);
            }
            if !moved {
                return;
            }
            tabs.sync_main_chart_target(cx);
            tabs.sync_inactive_chart_visibility(cx);
            cx.notify();
        });
        let hosts = &backend.read(cx).preset_charts[group];
        let holders: Vec<_> = hosts
            .order
            .iter()
            .chain(&hosts.parked)
            .filter_map(|name| hosts.by_name.get(name)?.view.as_ref()?.upgrade())
            .collect();
        // Release each lender before following a definition. A displaced Add may need that
        // very strip as its destination, and GPUI cannot lease an entity twice.
        let mut returns = Vec::new();
        for host in holders {
            host.update(cx, |tabs, c| tabs.collect_returns(&mut returns, c));
        }
        for (owner, detached, stack) in returns {
            owner.update(cx, |tabs, c| {
                tabs.accept_return(detached, stack, c);
                tabs.resume_sets(c);
                tabs.follow_coins(c);
                tabs.select_available();
                tabs.sync_inactive_chart_visibility(c);
                tabs.refresh_orderbook_gates(c);
                tabs.publish_host(true, c);
                c.notify();
            });
        }
        view.update(cx, |tabs, c| {
            tabs.resume_sets(c);
            tabs.restore_absent_sets(c);
        });
    }
}

impl ChartTabs {
    /// Move the original entity, including any still-open window, back to a live owner.
    fn collect_returns(
        &mut self,
        returns: &mut Vec<(Entity<Self>, bool, Stack)>,
        cx: &mut Context<Self>,
    ) {
        let hosts = &self.backend.read(cx).preset_charts[&self.group];
        let before = returns.len();
        for (detached, slots) in [(false, &mut self.custom), (true, &mut self.detached)] {
            let moved = slots.extract_if(.., |(_, _, stack)| {
                let origin = &stack.read(cx).origin_host;
                origin != &self.host && hosts.named(origin).is_some()
            });
            for stack in moved {
                if let Some(owner) = hosts.named(&stack.2.read(cx).origin_host) {
                    returns.push((owner, detached, stack));
                }
            }
        }
        if returns.len() != before {
            self.select_available();
            self.sync_inactive_chart_visibility(cx);
            self.publish_host(true, cx);
            cx.notify();
        }
    }

    /// The original observer may have belonged to a strip that no longer exists.
    fn accept_return(&mut self, detached: bool, stack: Stack, cx: &mut Context<Self>) {
        let (num, bucket, panel) = &stack;
        if !detached
            || self.backend.read(cx).preset_charts[&self.group].has_set(&self.host, *num, bucket)
        {
            self.observe_set(*num, bucket, panel, cx);
        } else {
            self.watch_regular_stack_target(panel, cx);
        }
        if detached {
            self.detached.push(stack);
        } else {
            self.custom.push(stack);
        }
    }

    /// Preserve the recipient's selected coin and merge only genuinely identical tab keys.
    fn receive(&mut self, transfer: Transfer, cx: &mut Context<Self>) {
        for (core, seq) in transfer.cursors {
            self.add_seq
                .entry(core)
                .and_modify(|s| *s = (*s).max(seq))
                .or_insert(seq);
        }
        if !transfer.main.is_empty()
            && (self.main_accepts_external() || !self.relocate(&transfer.main, cx))
        {
            self.ensure_main(cx);
            self.main.update(cx, |stack, cx| {
                let active = stack.active_target(cx);
                for (core, coin) in transfer.main.into_iter().chain(active) {
                    stack.open_or_focus(core, coin, crate::backend::ChartHistoryScope::Default, cx);
                }
            });
        }
        for (num, bucket, stack) in transfer.add {
            self.rehome_add(&transfer.from, num, &bucket, cx);
            if let Some(existing) = self.add_stack(num, &bucket) {
                let coins = stack.read(cx).coins(cx);
                existing.update(cx, |target, cx| {
                    for (core, coin) in coins {
                        target.add_coin(core, &coin, super::coin_search::MANUAL_COIN_TTL_MS, cx);
                    }
                });
            } else {
                self.watch_regular_stack_target(&stack, cx);
                self.add.push((num, bucket, stack));
            }
        }
        for (num, bucket, stack) in transfer.custom {
            let origin = &stack.read(cx).origin_host;
            if !self
                .backend
                .read(cx)
                .chart_specs
                .iter()
                .any(|s| s.matches(&self.group, origin, num, &bucket) && s.custom_coins.is_some())
            {
                // A preset placeholder has no user membership to hand over.
                continue;
            }
            self.observe_set(num, &bucket, &stack, cx);
            self.custom.push((num, bucket, stack));
        }
        self.detached.extend(transfer.detached);
        self.refresh_orderbook_gates(cx);
    }

    /// Only Add settings are copied. A saved set always retains its original address.
    pub(super) fn rehome_add(
        &self,
        from: &str,
        num: u32,
        bucket: &ChartBucket,
        cx: &mut Context<Self>,
    ) {
        if from == self.host {
            return;
        }
        self.backend.update(cx, |b, _| {
            if b.chart_specs
                .iter()
                .any(|s| s.matches(&self.group, &self.host, num, bucket))
            {
                return;
            }
            let Some(mut spec) = b
                .chart_specs
                .iter()
                .find(|s| s.matches(&self.group, from, num, bucket) && s.custom_coins.is_none())
                .cloned()
            else {
                return;
            };
            spec.host.clone_from(&self.host);
            b.chart_specs.push(spec);
            b.chart_specs_dirty = true;
        });
    }
}
