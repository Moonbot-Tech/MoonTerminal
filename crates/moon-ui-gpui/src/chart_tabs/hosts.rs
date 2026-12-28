//! Ordered chart blocks in a group window and their independently published state.

use std::collections::HashMap;

use gpui::{App, Context, Entity, WeakEntity};
use moon_core::config::ChartBucket;
use moon_core::session::CoreId;

use super::{AddChartStack, CUSTOM_NUM_BASE, ChartTabs, Tab, active::ActiveChart};
use crate::{Backend, backend::TabCharts, hotkeys::WindowTarget};

type Market = (CoreId, String);
type Stack = (u32, ChartBucket, Entity<AddChartStack>);

/// The strip publishes a snapshot so readers never lease a strip during its own update.
#[derive(Default)]
pub(crate) struct HostState {
    pub view: Option<WeakEntity<ChartTabs>>,
    pub visible: bool,
    pub shared: bool,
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
    pub by_name: HashMap<String, HostState>,
    pub rested: Option<ActiveChart>,
    pub revision: u64,
    next_custom: u32,
    waiting: Vec<Transfer>,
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

    /// A remembered identity suppresses fallback even if the pane is no longer visible.
    pub(crate) fn active(&self) -> Option<&ActiveChart> {
        let mut panes = self
            .live()
            .filter(|(_, s)| s.visible)
            .flat_map(|(_, s)| &s.panes);
        if let Some(last) = &self.rested {
            return panes.find(|p| p.same(last));
        }
        let first = panes.next()?;
        panes.next().is_none().then_some(first)
    }

    /// A plain window retains its comparison anchor and Main stack semantics.
    pub(crate) fn window_target(&self) -> WindowTarget {
        let mut shown = self.live().filter(|(_, s)| s.visible);
        let Some((_, first)) = shown.next() else {
            return WindowTarget::NoChart;
        };
        let Some((_, second)) = shown.next() else {
            return first
                .tab
                .as_ref()
                .map_or_else(|| first.target.clone().into(), |t| t.keys.clone());
        };
        let mut panes = first
            .panes
            .iter()
            .chain(&second.panes)
            .chain(shown.flat_map(|(_, s)| &s.panes));
        match (panes.next(), panes.next()) {
            (None, _) => WindowTarget::NoChart,
            (Some(pane), None) => WindowTarget::Market(pane.market.clone()),
            _ => WindowTarget::SeveralCharts,
        }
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
    pub(crate) fn reorder(&mut self, ordered: &[String]) -> Vec<Entity<ChartTabs>> {
        let removed = self
            .live()
            .filter(|(name, _)| !ordered.iter().any(|n| n == name))
            .filter_map(|(_, s)| s.view.as_ref()?.upgrade())
            .collect();
        self.order = ordered.to_vec();
        self.ordered = true;
        self.revision = self.revision.wrapping_add(1);
        removed
    }
}

impl ChartTabs {
    /// A single counter covers all hosts, including numbers reserved by detached or parked tabs.
    pub(super) fn issue_custom(&self, cx: &mut Context<Self>) -> Option<u32> {
        self.backend.update(cx, |b, _| {
            let next = b
                .chart_specs
                .iter()
                .filter(|s| s.group == self.group && s.num >= CUSTOM_NUM_BASE)
                .map(|s| s.num)
                .max()
                .unwrap_or(CUSTOM_NUM_BASE - 1)
                .checked_add(1)?;
            let hosts = b.preset_charts.entry(self.group.clone()).or_default();
            let num = next.max(hosts.next_custom);
            hosts.next_custom = num.checked_add(1)?;
            Some(num)
        })
    }

    /// Register before restoring stacks so each publication already has an address.
    pub(super) fn register_host(&self, cx: &mut Context<Self>) {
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
            // A close can drop the last strong handle before the dock reports its new order.
            // Keep the published markets and numbered stacks until that report arrives.
            this.backend.update(cx, |b, c| {
                let Some(hosts) = b.preset_charts.get_mut(&this.group) else {
                    return;
                };
                let Some(state) = hosts.by_name.get_mut(&this.host) else {
                    return;
                };
                if state.view.as_ref().map(|view| view.entity_id()) != Some(id) {
                    return;
                }
                if !b.quitting
                    && b.group_windows.contains_key(&this.group)
                    && (!state.open.is_empty()
                        || !this.add.is_empty()
                        || !this.custom.is_empty()
                        || !this.detached.is_empty())
                {
                    hosts.waiting.push(Transfer {
                        from: this.host.clone(),
                        main: std::mem::take(&mut state.open),
                        add: std::mem::take(&mut this.add),
                        custom: std::mem::take(&mut this.custom),
                        detached: std::mem::take(&mut this.detached),
                        cursors: std::mem::take(&mut this.add_seq),
                    });
                    let group = this.group.clone();
                    let backend = c.entity();
                    c.defer(move |app| handover(&backend, &group, Vec::new(), app));
                }
                hosts.by_name.remove(&this.host);
                b.refresh_chart_window(&this.group, true);
            });
        })
        .detach();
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
                s.numbers.contains(&n) || super::blocks::has_number(b, &self.group, name, n)
            })
            .map(|(name, _)| name)
            .or_else(|| b.main_host(&self.group));
        owner == Some(&self.host) && self.accepts_detect(n, core)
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
        let numbers = self.add.iter().chain(&self.detached).map(|s| s.0).collect();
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
            state.visible = self.host_visible;
            state.panes = panes;
            state.numbers = numbers;
            if leads {
                state.target = keys.market();
                state.tab = None;
            } else {
                state.tab = Some(TabCharts { keys, books });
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
            if view.read(cx).docked(cx) {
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
                Transfer {
                    from: tabs.host.clone(),
                    main: tabs.main.update(cx, |stack, cx| stack.take_markets(cx)),
                    add: std::mem::take(&mut tabs.add),
                    custom: std::mem::take(&mut tabs.custom),
                    detached: std::mem::take(&mut tabs.detached),
                    cursors: std::mem::take(&mut tabs.add_seq),
                }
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
    if let Some((view, transfers)) = next
        && !transfers.is_empty()
    {
        view.update(cx, |tabs, cx| {
            for transfer in transfers {
                tabs.receive(transfer, cx);
            }
            tabs.sync_main_chart_target(cx);
            tabs.sync_inactive_chart_visibility(cx);
            cx.notify();
        });
    }
}

impl ChartTabs {
    /// Preserve the recipient's selected coin and merge only genuinely identical tab keys.
    fn receive(&mut self, transfer: Transfer, cx: &mut Context<Self>) {
        for (core, seq) in transfer.cursors {
            self.add_seq
                .entry(core)
                .and_modify(|s| *s = (*s).max(seq))
                .or_insert(seq);
        }
        if !transfer.main.is_empty() {
            self.ensure_main(cx);
            self.main.update(cx, |stack, cx| {
                let active = stack.active_target(cx);
                for (core, coin) in transfer.main.into_iter().chain(active) {
                    stack.open_or_focus(core, coin, crate::backend::ChartHistoryScope::Default, cx);
                }
            });
        }
        for (custom, stacks) in [(false, transfer.add), (true, transfer.custom)] {
            for (num, bucket, stack) in stacks {
                self.rehome_spec(&transfer.from, num, &bucket, cx);
                if let Some(existing) = self.add_stack(num, &bucket) {
                    let coins = stack.read(cx).coins(cx);
                    existing.update(cx, |target, cx| {
                        for (core, coin) in coins {
                            target.add_coin(
                                core,
                                &coin,
                                super::coin_search::MANUAL_COIN_TTL_MS,
                                cx,
                            );
                        }
                    });
                } else if custom {
                    self.watch_custom_stack(num, &bucket, &stack, cx);
                    self.custom.push((num, bucket, stack));
                } else {
                    self.watch_regular_stack_target(&stack, cx);
                    self.add.push((num, bucket, stack));
                }
            }
        }
        self.detached.extend(transfer.detached);
        self.refresh_orderbook_gates(cx);
    }

    /// Keep a detached address until repin, then move its settings with its charts.
    pub(super) fn rehome_spec(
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
            let Some(pos) = b
                .chart_specs
                .iter()
                .position(|s| s.matches(&self.group, from, num, bucket))
            else {
                return;
            };
            if b.chart_specs
                .iter()
                .any(|s| s.matches(&self.group, &self.host, num, bucket))
            {
                b.chart_specs.remove(pos);
            } else {
                b.chart_specs[pos].host.clone_from(&self.host);
            }
            b.chart_specs_dirty = true;
        });
    }
}
