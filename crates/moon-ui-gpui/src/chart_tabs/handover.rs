//! Transfers between chart strips, parked loans and service while the dock is empty.

use gpui::{App, Context, Entity};
use moon_core::session::CoreId;
use std::collections::HashMap;

use super::{
    AddChartStack, CUSTOM_NUM_BASE, ChartTabs, Tab,
    hosts::{Market, Stack},
};
use crate::Backend;

/// Open charts of a removed strip. Main is rebuilt by market so its observers belong to the
/// receiver. Numbered stacks move intact with their timers, pins and comparison anchors.
pub(super) struct Transfer {
    #[cfg(test)]
    pub(super) from: String,
    pub(super) main: Vec<Market>,
    pub(super) add: Vec<Stack>,
    pub(super) custom: Vec<Stack>,
    pub(super) detached: Vec<Stack>,
    pub(super) cursors: HashMap<CoreId, u64>,
}

/// Close stale charts while a stack is unreachable from any strip, even without
/// a detached window. The switch log is bounded, so waiting until return can lose a switch.
fn watch_held(backend: &Entity<Backend>, group: &str, cx: &mut App) {
    let b = backend.read(cx);
    let Some(hosts) = b.preset_charts.get(group) else {
        return;
    };
    let needed = !hosts.loans.is_empty() || !hosts.waiting.is_empty();
    if needed == hosts.held_watch.is_some() {
        return;
    }
    let name = group.to_owned();
    let seq = b.market_switch_seq();
    let watch = needed.then(|| {
        cx.observe(backend, move |backend, cx| {
            close_held_markets(&backend, &name, cx);
        })
    });
    backend.update(cx, |b, _| {
        if let Some(hosts) = b.preset_charts.get_mut(group) {
            hosts.held_watch = watch;
            hosts.held_switch_seq = seq;
        }
    });
}

/// Take a snapshot before updating stacks, whose observers may use the backend.
fn close_held_markets(backend: &Entity<Backend>, group: &str, cx: &mut App) {
    let b = backend.read(cx);
    let Some(hosts) = b.preset_charts.get(group) else {
        return;
    };
    if hosts.held_watch.is_none() || hosts.held_switch_seq == b.market_switch_seq() {
        return;
    }
    let (cores, seq) = b.market_switches_after(hosts.held_switch_seq);
    let stacks = backend.update(cx, |b, _| {
        let Some(hosts) = b.preset_charts.get_mut(group) else {
            return Vec::new();
        };
        hosts.held_switch_seq = seq;
        let mut stacks: Vec<_> = hosts.loans.iter().map(|s| s.2.clone()).collect();
        for transfer in &mut hosts.waiting {
            transfer.main.retain(|(id, _)| !cores.contains(id));
            stacks.extend(
                transfer
                    .add
                    .iter()
                    .chain(&transfer.custom)
                    .map(|s| s.2.clone()),
            );
        }
        stacks
    });
    for stack in stacks {
        stack.update(cx, |a, c| {
            for core in &cores {
                a.close_core(*core, c);
            }
        });
    }
}

/// Park the charts, never the trading targets. Deferred to avoid a nested Backend update.
pub(crate) fn handover(
    backend: &Entity<Backend>,
    group: &str,
    removed: Vec<Entity<ChartTabs>>,
    cx: &mut App,
) {
    close_held_markets(backend, group, cx);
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
                // Deferred removal can precede this strip's own backend observer.
                tabs.sync_market_switch_closes(cx);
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
        hosts.detached_watch = None;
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
        let (mut returns, unclaimed) = backend.update(cx, |b, c| {
            let hosts = b.preset_charts.get_mut(group).expect("live chart group");
            let mut returns = Vec::new();
            let mut unclaimed = Vec::new();
            for stack in std::mem::take(&mut hosts.loans) {
                if let Some(owner) = hosts.named(&stack.2.read(c).origin_host) {
                    returns.push((owner, false, stack));
                } else {
                    unclaimed.push(stack);
                }
            }
            (returns, unclaimed)
        });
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
            let mut restored = false;
            for stack in unclaimed {
                restored |= tabs.receive_add(stack, c);
            }
            if restored {
                tabs.sync_inactive_chart_visibility(c);
                tabs.publish_host(true, c);
                c.notify();
            }
            tabs.resume_sets(c);
            tabs.restore_absent_sets(c);
        });
    } else {
        // Even a final repin with no surviving window needs a current cursor.
        // Its stack already consumed earlier switches while the strip was live.
        let active = backend
            .read(cx)
            .detached_chart_windows
            .iter()
            .any(|(g, _)| g == group);
        let watch = active.then(|| {
            let name = group.to_owned();
            cx.observe(backend, move |backend, cx| {
                service_detached(&backend, &name, cx);
            })
        });
        backend.update(cx, |b, _| {
            let seq = b.market_switch_seq();
            if let Some(hosts) = b.preset_charts.get_mut(group) {
                if hosts.detached_watch.is_none() {
                    hosts.window_switch_seq = seq;
                }
                hosts.detached_watch = watch;
            }
        });
        service_detached(backend, group, cx);
    }
    watch_held(backend, group, cx);
}

/// Only detached stacks remain active in a chartless dock. A closed window in transit
/// waits as a docked tab, so its geometry cannot reopen it during a restart.
fn service_detached(backend: &Entity<Backend>, group: &str, cx: &mut App) {
    let b = backend.read(cx);
    let Some(hosts) = b.preset_charts.get(group) else {
        return;
    };
    if b.quitting || hosts.live().next().is_some() {
        return;
    }
    let mut windows = Vec::new();
    for name in &hosts.parked {
        if let Some(view) = hosts
            .by_name
            .get(name)
            .and_then(|s| s.view.as_ref()?.upgrade())
        {
            windows.extend(view.read(cx).detached.iter().cloned());
        }
    }
    windows.extend(
        hosts
            .waiting
            .iter()
            .flat_map(|t| t.detached.iter().cloned()),
    );
    let active = b.detached_chart_windows.iter().any(|(g, _)| g == group);
    let (cores, seq) = b.market_switches_after(hosts.window_switch_seq);
    if !active || seq != hosts.window_switch_seq {
        backend.update(cx, |b, _| {
            if let Some(hosts) = b.preset_charts.get_mut(group) {
                hosts.window_switch_seq = seq;
                if !active {
                    hosts.detached_watch = None;
                }
            }
        });
        for core in cores {
            for (_, _, stack) in &windows {
                stack.update(cx, |s, c| s.close_core(core, c));
            }
        }
    }
    if active && !windows.is_empty() {
        super::ingest::feed_windows(backend, group, &windows, cx);
    }
    if backend.read(cx).chart_repin_request.is_empty() {
        return;
    }
    let closed = backend.update(cx, |b, cx| {
        let mut closed = Vec::new();
        let Some(hosts) = b.preset_charts.get_mut(group) else {
            return closed;
        };
        b.chart_repin_request.retain(|(g, owner, n, bucket)| {
            if g != group {
                return true;
            }
            for transfer in &mut hosts.waiting {
                if let Some(i) = transfer.detached.iter().position(|(num, key, panel)| {
                    num == n && key == bucket && panel.read(cx).origin_host == *owner
                }) {
                    let stack = transfer.detached.remove(i);
                    closed.push((owner.clone(), *n, bucket.clone(), stack.2.clone()));
                    if *n >= CUSTOM_NUM_BASE {
                        transfer.custom.push(stack);
                    } else {
                        transfer.add.push(stack);
                    }
                    return false;
                }
            }
            true
        });
        closed
    });
    for (owner, num, bucket, panel) in closed {
        panel.update(cx, |s, c| s.set_detached(false, c));
        super::common::upsert_spec(backend, group, &owner, num, &bucket, cx, |s| {
            s.detached = None
        });
    }
}

impl ChartTabs {
    /// Taking stacks once makes a later release of a parked entity a no-op.
    pub(super) fn transfer(&mut self, mut main: Vec<Market>) -> Transfer {
        // Only the symbolic display belongs to the definition. Keep any user opens.
        if let Some((_, display)) = self.followed.iter().find(|(key, _)| *key == Tab::Main) {
            main.retain(|market| market != display);
        }
        Transfer {
            #[cfg(test)]
            from: self.host.clone(),
            main,
            add: std::mem::take(&mut self.add),
            custom: std::mem::take(&mut self.custom),
            detached: std::mem::take(&mut self.detached),
            cursors: self.add_seq.clone(),
        }
    }

    /// A declaration can displace a loan before the strip consumes the current
    /// switch notification. Catch up this stack before the shared watch takes over.
    pub(super) fn park_loan(&self, stack: Stack, cx: &mut Context<Self>) {
        let (changed, _) = self
            .backend
            .read(cx)
            .market_switches_after(self.last_market_switch_seq);
        stack.2.update(cx, |s, c| {
            for core in changed {
                s.close_core(core, c);
            }
            s.set_scene_visible(false, c);
            s.set_orderbook_suspended(true, c);
        });
        self.backend.update(cx, |b, _| {
            b.preset_charts
                .entry(self.group.clone())
                .or_default()
                .loans
                .push(stack);
        });
        watch_held(&self.backend, &self.group, cx);
    }

    /// Once the declaration goes away, a borrowed address can replace a placeholder
    /// or its symbolic display. A reader's own coins still reserve their address.
    pub(super) fn reoffer_loans(&mut self, cx: &mut Context<Self>) {
        let Some(hosts) = self.backend.read(cx).preset_charts.get(&self.group) else {
            return;
        };
        if hosts.loans.is_empty() || self.preview || !self.owns_main(cx) {
            return;
        }
        let mut available = false;
        for (num, bucket, _) in &hosts.loans {
            let key = Tab::Add(*num, bucket.clone());
            if self.definition(&key).is_some() {
                continue;
            }
            if let Some(i) = self
                .add
                .iter()
                .position(|(n, b, _)| n == num && b == bucket)
            {
                let own = self.add[i].2.read(cx);
                let display = self
                    .followed
                    .iter()
                    .find(|(k, _)| k == &key)
                    .map(|(_, m)| m);
                if own.origin_host != self.host
                    || own.coins(cx).iter().any(|coin| Some(coin) != display)
                {
                    continue;
                }
                self.add.remove(i);
            }
            available = true;
        }
        if !available {
            return;
        }
        // Release this strip's lease before returning loans to their current owners.
        let backend = self.backend.clone();
        let group = self.group.clone();
        cx.defer(move |app| handover(&backend, &group, Vec::new(), app));
    }

    /// Move the original entity, including any still-open window, back to a live owner.
    fn collect_returns(
        &mut self,
        returns: &mut Vec<(Entity<Self>, bool, Stack)>,
        cx: &mut Context<Self>,
    ) {
        let hosts = &self.backend.read(cx).preset_charts[&self.group];
        let before = returns.len();
        for (detached, slots) in [
            (false, &mut self.add),
            (false, &mut self.custom),
            (true, &mut self.detached),
        ] {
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
        let custom =
            self.backend.read(cx).preset_charts[&self.group].has_set(&self.host, *num, bucket);
        if custom {
            self.observe_set(*num, bucket, panel, cx);
        } else {
            panel.update(cx, |s, c| s.set_orderbook_suspended(false, c));
            self.watch_regular_stack_target(panel, cx);
        }
        if detached {
            self.detached.push(stack);
        } else if custom {
            let key = Tab::Custom(*num, bucket.clone());
            self.custom.push(stack);
            self.restore_binding(key, cx);
        } else {
            // A rebuilt owner may already have bound a fresh Add before the loan returned.
            if let Some(i) = self
                .add
                .iter()
                .position(|(n, b, _)| n == num && b == bucket)
            {
                let earlier = self.add.remove(i);
                if earlier.2.read(cx).origin_host == self.host {
                    Self::merge_add(panel, &earlier.2, cx);
                } else {
                    self.park_loan(earlier, cx);
                }
            }
            let key = Tab::Add(*num, bucket.clone());
            self.add.push(stack);
            self.add.sort_by_key(|(n, b, _)| (*n, b.clone()));
            self.restore_binding(key, cx);
        }
    }

    /// Preserve any coins already received under the same Add address.
    pub(super) fn merge_add(
        target: &Entity<AddChartStack>,
        source: &Entity<AddChartStack>,
        cx: &mut App,
    ) {
        let coins = source.read(cx).coins(cx);
        target.update(cx, |stack, cx| {
            for (core, coin) in coins {
                stack.add_coin(core, &coin, super::coin_search::MANUAL_COIN_TTL_MS, cx);
            }
        });
    }

    /// Receive a docked Add or a repin without merging coins across owner addresses.
    /// A parked loan can use a free address again when the next layout releases it.
    pub(super) fn receive_add(&mut self, stack: Stack, cx: &mut Context<Self>) -> bool {
        let (num, bucket, panel) = &stack;
        let origin = &panel.read(cx).origin_host;
        let existing = self.add_stack(*num, bucket);
        if origin != &self.host
            && (self.definition(&Tab::Add(*num, bucket.clone())).is_some()
                || existing
                    .as_ref()
                    .is_some_and(|s| &s.read(cx).origin_host != origin))
        {
            self.park_loan(stack, cx);
            return false;
        }
        if let Some(existing) = existing {
            if &existing.read(cx).origin_host == origin {
                Self::merge_add(&existing, panel, cx);
                return true;
            }
            // The incoming stack is our own. Keep the earlier loan available to its owner.
            if let Some(i) = self.add.iter().position(|s| s.2 == existing) {
                let loan = self.add.remove(i);
                self.park_loan(loan, cx);
            }
        }
        panel.update(cx, |s, c| s.set_orderbook_suspended(false, c));
        self.watch_regular_stack_target(panel, cx);
        self.add.push(stack);
        self.add.sort_by_key(|(n, b, _)| (*n, b.clone()));
        true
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
        for stack in transfer.add {
            self.receive_add(stack, cx);
        }
        for (num, bucket, stack) in transfer.custom {
            let origin = &stack.read(cx).origin_host;
            if super::desktop::parked_copy(self.backend.read(cx), &self.group, origin, num) {
                continue;
            }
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
}
