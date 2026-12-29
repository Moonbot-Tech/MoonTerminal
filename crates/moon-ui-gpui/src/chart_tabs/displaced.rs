//! Preserve user charts when a preset dedicates a tab to a single market.

use gpui::{App, Context};
use moon_core::config::presets::sections::blocks::{CoinRef, CoreRef};
use moon_core::session::CoreId;

use super::{ChartTabs, Tab, coin_search::MANUAL_COIN_TTL_MS};
use crate::backend::ChartHistoryScope;

type Market = (CoreId, String);

impl ChartTabs {
    /// A follower owns its previous display, never the reader's pre-existing charts.
    pub(super) fn preserve_displaced(
        &mut self,
        key: &Tab,
        target: &Market,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous = self
            .followed
            .iter()
            .find(|(tab, _)| tab == key)
            .map(|(_, m)| m);
        let mut coins = match key {
            Tab::Main => self
                .main
                .read(cx)
                .chart_panels()
                .filter_map(|p| p.read(cx).active_target())
                .collect(),
            // A saved set is already safe at its original address. Its display can be
            // replaced repeatedly without opening another tab for those same coins.
            Tab::Custom(..) => return true,
            Tab::Add(n, b) => {
                let Some(stack) = self.bound_stack(*n, b, cx) else {
                    return false;
                };
                stack.read(cx).coins(cx)
            }
        };
        let clear_main = coins.len() > 1 && *key == Tab::Main;
        coins.retain(|coin| coin != target && Some(coin) != previous);
        if !coins.is_empty() && !self.relocate(&coins, cx) {
            return false;
        }
        self.followed.retain(|(tab, _)| tab != key);
        self.followed.push((key.clone(), target.clone()));
        if clear_main {
            self.main.update(cx, |stack, cx| stack.take_markets(cx));
        }
        true
    }

    /// The dock order decides which stack takes the displaced coins.
    pub(super) fn relocate(&mut self, coins: &[Market], cx: &mut Context<Self>) -> bool {
        let views: Vec<_> = self
            .backend
            .read(cx)
            .preset_charts
            .get(&self.group)
            .into_iter()
            .flat_map(super::hosts::ChartHosts::live)
            .filter_map(|(_, state)| state.view.as_ref()?.upgrade())
            .collect();
        for view in views {
            let accepted = if view.entity_id() == cx.entity_id() {
                self.accept_stack(coins, cx)
            } else {
                view.update(cx, |peer, c| peer.accept_stack(coins, c))
            };
            if accepted {
                return true;
            }
        }
        self.ordinary_tab(coins.to_vec(), cx).is_some()
    }

    /// Respect the currently selected market when adding coins to another Main.
    fn accept_stack(&self, coins: &[Market], cx: &mut App) -> bool {
        let accepts = |tab: &moon_core::config::presets::sections::blocks::ChartTab| {
            matches!(tab.coin, CoinRef::Stack)
                && !matches!(tab.core, CoreRef::Uid(id) if coins.iter().any(|(core,_)|*core!=id))
        };
        let main = self.block.is_none() || self.definition(&Tab::Main).is_some_and(accepts);
        if main {
            self.main.update(cx, |s, c| {
                let active = s.active_target(c);
                for (id, coin) in coins.iter().cloned().chain(active) {
                    s.open_or_focus(id, coin, ChartHistoryScope::Default, c);
                }
            });
            return true;
        }
        for (_, key) in &self.bindings {
            if let Tab::Add(n, bucket) = key
                && self.definition(key).is_some_and(accepts)
                && let Some(stack) = self.add_stack(*n, bucket)
            {
                stack.update(cx, |s, c| {
                    for (id, coin) in coins {
                        s.add_coin(*id, coin, MANUAL_COIN_TTL_MS, c);
                    }
                });
                return true;
            }
        }
        false
    }
}
