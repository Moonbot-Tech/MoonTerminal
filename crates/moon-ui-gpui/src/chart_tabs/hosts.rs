//! Ordered chart blocks in a group window and their independently published state.

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use gpui::{AnyWindowHandle, App, Context, Entity, WeakEntity, WindowId};
use moon_core::config::{ChartBucket, presets::drafts::KeptDraft};
use moon_core::session::CoreId;

use super::{
    AddChartStack, CUSTOM_NUM_BASE, ChartTabs, Tab,
    active::ActiveChart,
    handover::{Transfer, handover},
};
use crate::{
    Backend,
    backend::TabCharts,
    hotkeys::{ExitScope, WindowTarget},
};

pub(super) type Market = (CoreId, String);
pub(super) type Stack = (u32, ChartBucket, Entity<AddChartStack>);

#[cfg(test)]
mod tests;

/// The strip publishes a snapshot so readers never lease a strip during its own update.
#[derive(Default)]
pub(crate) struct HostState {
    pub view: Option<WeakEntity<ChartTabs>>,
    pub window: Option<AnyWindowHandle>,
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
    pub numbers: Vec<(u32, ChartBucket)>,
    held: Vec<(u32, ChartBucket)>,
}

/// An explicit empty dock differs from a window under construction.
#[derive(Default)]
pub(crate) struct ChartHosts {
    pub order: Vec<String>,
    /// Only installed Detects instances can admit a routed alert to this group's Main.
    pub detects: Vec<String>,
    pub ordered: bool,
    pub parked: Vec<String>,
    /// A v1 manual dock may retain a strip outside its layout.
    pub legacy_hidden: bool,
    /// Only a visible docked book can expose the retained strip's coin.
    pub visible_book: Option<WeakEntity<crate::panels::ExchangeBooksPanel>>,
    pub by_name: HashMap<String, HostState>,
    pub rested: Option<ActiveChart>,
    pub(super) secondary_rests: HashMap<WindowId, ActiveChart>,
    pub revision: u64,
    next_custom: u32,
    pub(super) cursors: HashMap<CoreId, u64>,
    /// One rest per window, newest last. Keys and books still use only their local rest.
    pub(super) rest_order: Vec<WindowId>,
    /// The rest may stay put while its last visible neighbour goes away.
    pub(super) last_mark: Option<(AnyWindowHandle, gpui::EntityId)>,
    pub(super) multiple_visible: bool,
    pub(super) waiting: Vec<Transfer>,
    /// A declaration occupying a borrowed address cannot displace the lender's coins.
    pub(super) loans: Vec<Stack>,
    /// Waiting charts have no strip observer. Drop this subscription on the last return.
    pub(super) held_watch: Option<gpui::Subscription>,
    pub(super) held_switch_seq: u64,
    pub(super) windows: HashMap<CoreId, super::ingest::WindowCursor>,
    pub(super) window_switch_seq: u64,
    /// Keep detached windows serviced while no strip can drain the group's feed.
    pub(super) detached_watch: Option<gpui::Subscription>,
    /// The stack can outlive its strip through a detached window or a pending transfer.
    sets: HashMap<(String, u32, ChartBucket), WeakEntity<AddChartStack>>,
}

impl ChartHosts {
    /// Expire a pointer rest before the next owner can publish panes under the same names.
    pub(crate) fn forget_window(&mut self, id: WindowId) {
        self.secondary_rests.remove(&id);
        self.rest_order.retain(|w| *w != id);
    }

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
        self.tracked_set(origin, num, bucket).is_some()
    }

    /// A borrowed set may have moved to another strip while its window was open.
    pub(super) fn tracked_set(
        &self,
        origin: &str,
        num: u32,
        bucket: &ChartBucket,
    ) -> Option<Entity<AddChartStack>> {
        self.sets
            .get(&(origin.to_owned(), num, bucket.clone()))
            .and_then(WeakEntity::upgrade)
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

    /// Geometry, keyboard focus and chart commands never cross native coordinate spaces.
    /// No handle means a group-wide reader such as the report's copy numbering.
    pub(crate) fn live_in(
        &self,
        window: Option<WindowId>,
    ) -> impl Iterator<Item = (&str, &HostState)> {
        self.live().filter(move |(_, state)| {
            window.is_none_or(|id| state.window.is_some_and(|handle| handle.window_id() == id))
        })
    }

    /// Keep a group-wide view for callers looking up a known pane identity.
    pub(crate) fn visible_panes(&self) -> impl Iterator<Item = &ActiveChart> {
        self.panes_in(None)
    }

    /// Covered and parked strips cannot provide a window command target.
    pub(crate) fn panes_in(&self, window: Option<WindowId>) -> impl Iterator<Item = &ActiveChart> {
        self.live_in(window)
            .filter(|(_, s)| s.visible)
            .flat_map(|(_, s)| &s.panes)
    }

    /// A vanished mark suppresses fallback until the next rest, only in its own window.
    pub(super) fn rest_in(&self, window: Option<WindowId>) -> Option<&ActiveChart> {
        if let Some(mark) = window.and_then(|id| self.secondary_rests.get(&id)) {
            return Some(mark);
        }
        let mark = self.rested.as_ref()?;
        let owner = self.by_name.get(&mark.host).and_then(|state| state.window);
        window
            .is_none_or(|id| owner.is_none_or(|h| h.window_id() == id))
            .then_some(mark)
    }

    /// Resolve a remembered pane or the only possible local choice.
    pub(crate) fn active_in(&self, window: Option<WindowId>) -> Option<&ActiveChart> {
        let mut panes = self.panes_in(window);
        if let Some(last) = self.rest_in(window) {
            return panes.find(|p| p.same(last));
        }
        let first = panes.next()?;
        panes.next().is_none().then_some(first)
    }

    /// A single-window stand can inspect the publication before the handle is registered.
    #[cfg(test)]
    pub(crate) fn active(&self) -> Option<&ActiveChart> {
        self.active_in(None)
    }

    /// With multiple hosts, count visible panes even if just one host is uncovered.
    pub(crate) fn window_target(&self, window: Option<WindowId>) -> (WindowTarget, ExitScope) {
        let mut panes = self.panes_in(window);
        match (panes.next(), panes.next()) {
            (None, _)
                if self.live_in(window).nth(1).is_some()
                    && self.live_in(window).all(|(_, s)| !s.visible) =>
            {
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

/// A live strip allocates in one group. An editor copy may reach any group at publication.
pub(crate) struct SetNumbers {
    used: BTreeSet<u32>,
    floor: u32,
}

impl SetNumbers {
    /// Gather stored, parked, declared and undoable sets without leasing the issuing strip.
    fn collect(b: &Backend, group: Option<&str>, except: Option<&KeptDraft>) -> Self {
        let included = |name: &str| group.is_none_or(|g| g == name);
        let mut used = b
            .chart_specs
            .iter()
            .filter(|s| included(&s.group))
            .map(|s| s.num)
            .chain(super::blocks::declared_sets(b, group))
            .filter(|&num| num >= CUSTOM_NUM_BASE)
            .collect::<BTreeSet<_>>();
        let mut floor = CUSTOM_NUM_BASE;
        used.extend(b.persistence.borrow().pending_copy_numbers());
        for (_, hosts) in b.preset_charts.iter().filter(|(g, _)| included(g)) {
            floor = floor.max(hosts.next_custom);
            used.extend(
                hosts
                    .by_name
                    .values()
                    .flat_map(|host| host.custom.iter().copied()),
            );
            used.extend(
                hosts
                    .sets
                    .iter()
                    .filter_map(|((_, n, _), stack)| stack.upgrade().map(|_| *n)),
            );
        }
        for item in b.presets.drafts.iter().filter(|item| {
            item.group.as_deref().is_none_or(included)
                && !except.is_some_and(|own| Arc::ptr_eq(&own.record, &item.record))
        }) {
            used.extend(item.record.draft.declared_sets());
        }
        Self { used, floor }
    }

    /// The current draft is excluded only for the collision check against other owners.
    pub(crate) fn for_editor(b: &Backend, except: Option<&KeptDraft>) -> Self {
        Self::collect(b, None, except)
    }

    /// An outstanding address can have been taken by another window since duplication.
    pub(crate) fn taken(&self, number: u32) -> bool {
        self.used.contains(&number)
    }

    /// Legacy files may have an extreme address. Use a gap only at the codec limit.
    pub(crate) fn issue(&mut self, held: impl IntoIterator<Item = u32>) -> Option<u32> {
        self.used
            .extend(held.into_iter().filter(|&n| n >= CUSTOM_NUM_BASE));
        let next = self
            .used
            .last()
            .copied()
            .unwrap_or_default()
            .saturating_add(1)
            .max(self.floor);
        let last = i32::MAX as u32;
        let number = if next <= last {
            next
        } else {
            (CUSTOM_NUM_BASE..=last).find(|n| !self.used.contains(n))?
        };
        self.used.insert(number);
        Some(number)
    }
}

impl ChartTabs {
    /// Include newly bound and detached stacks that this strip has not yet published.
    pub(super) fn issue_custom(&self, cx: &mut Context<Self>) -> Option<u32> {
        self.backend.update(cx, |b, _| {
            let mut numbers = SetNumbers::collect(b, Some(&self.group), None);
            let local = self.custom.iter().chain(&self.detached).map(|s| s.0).chain(
                self.bindings.iter().filter_map(|(_, key)| match key {
                    Tab::Custom(num, _) => Some(*num),
                    _ => None,
                }),
            );
            let num = numbers.issue(local)?;
            let hosts = b.preset_charts.entry(self.group.clone()).or_default();
            hosts.next_custom = num + 1;
            Some(num)
        })
    }

    /// Register before restoring stacks so each publication already has an address.
    pub(super) fn register_host(&mut self, cx: &mut Context<Self>) {
        cx.observe(&self.main, |tabs, _, c| tabs.retire_empty_main(c))
            .detach();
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
                    window: Some(self.window_handle),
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
                // A replacement in the same window still inherits the released charts.
                // A new secondary dock owns its reserved strip even before its first draw.
                if !b.quitting
                    && !b
                        .preset_windows
                        .reserved
                        .get(&this.group)
                        .is_some_and(|names| names.contains(&this.host))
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
                b.refresh_chart_mark(&this.group, c);
                b.refresh_chart_window(&this.group, true);
            });
        })
        .detach();
    }

    /// Skip presses and detects handled elsewhere. Market switches retire this
    /// strip's own charts, so only the close pass may advance their cursor.
    pub(super) fn resume(&mut self, b: &Backend) {
        self.last_super_zoom_rev = b.super_zoom_rev;
        self.last_switch_charts_rev = b.switch_charts_rev;
        self.last_close_all_charts_rev = b.close_all_charts_rev;
        self.last_center_chart_rev = b.center_chart_rev;
        self.last_close_active_chart_rev = b.close_active_chart_rev;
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
            .is_some_and(|h| {
                h.order.contains(&self.host)
                    && h.by_name
                        .get(&self.host)
                        .is_some_and(|s| s.window == Some(self.window_handle))
            })
    }

    /// Use the same selection for opens, rail changes and untargeted detects.
    pub(super) fn owns_main(&self, cx: &App) -> bool {
        self.backend
            .read(cx)
            .main_host_in(&self.group, Some(self.window_handle.window_id()))
            == Some(&self.host)
    }

    /// Multiple hosts consume a numbered detect exactly once.
    pub(super) fn multiple_hosts(&self, cx: &App) -> bool {
        self.backend
            .read(cx)
            .preset_charts
            .get(&self.group)
            .is_some_and(|h| {
                h.live_in(Some(self.window_handle.window_id()))
                    .nth(1)
                    .is_some()
            })
    }

    /// Rank across all strips before using dock order to break ties. An earlier
    /// holder must not shadow a later declaration, even with a different bucket.
    pub(super) fn detect_destination(
        &self,
        n: u32,
        core: CoreId,
        ordinary: &ChartBucket,
        cx: &App,
    ) -> Option<ChartBucket> {
        use super::blocks::{DetectRoute, detect_bucket};
        let b = self.backend.read(cx);
        let hosts = b.preset_charts.get(&self.group)?;
        let mut own = None;
        let mut held = None;
        let mut fallback = ordinary.clone();
        for (name, state) in hosts.live_in(Some(self.window_handle.window_id())) {
            let key = match detect_bucket(b, &self.group, name, n, core) {
                DetectRoute::Declared(bucket) => return (name == self.host).then_some(bucket),
                DetectRoute::Fallback(bucket) => bucket,
                DetectRoute::Ordinary => ordinary.clone(),
            };
            if name == self.host {
                fallback = key.clone();
            }
            if own.is_none() && state.numbers.iter().any(|(num, b)| *num == n && *b == key) {
                own = Some((name, key));
            }
            if held.is_none()
                && let Some((_, bucket)) = state
                    .held
                    .iter()
                    .find(|(num, b)| *num == n && super::ingest::accepts(b, core, ordinary))
            {
                held = Some((name, bucket.clone()));
            }
        }
        if let Some((owner, bucket)) = own.or(held) {
            return (owner == self.host).then_some(bucket);
        }
        self.owns_main(cx).then_some(fallback)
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
        if self.preview {
            return;
        }
        let keys = self.screen_target(cx);
        let leads = self.leads_header(cx);
        let books = (!leads).then(|| self.books_coin(cx)).flatten();
        let panes = self.visible_panes(cx);
        let id = cx.entity_id();
        let mut numbers = Vec::new();
        let mut held = Vec::new();
        for (n, b, panel) in self.add.iter().chain(&self.detached) {
            if *n >= CUSTOM_NUM_BASE {
                continue;
            }
            if panel.read(cx).origin_host == self.host {
                numbers.push((*n, b.clone()));
            } else {
                held.push((*n, b.clone()));
            }
        }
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
            state.held = held;
            if leads {
                state.target = keys.market();
                state.tab = None;
            } else {
                state.tab = Some(TabCharts { keys, books });
            }
            if changed {
                if hosts.live().any(|(_, state)| state.shared) {
                    bcx.notify();
                }
                b.refresh_chart_mark(&self.group, bcx);
            }
            b.refresh_chart_window(&self.group, initial);
        });
        self.sync_chart_books(cx);
    }
}
