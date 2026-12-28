//! Preserve user charts when a preset dedicates a tab to a single market.

use gpui::{App, Context};
use moon_core::config::presets::sections::blocks::CoinRef;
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
    ) {
        let prior = self.followed.iter().position(|(tab, _)| tab == key);
        let previous = prior.map(|i| self.followed.swap_remove(i).1);
        self.followed.push((key.clone(), target.clone()));
        let mut coins = match key {
            Tab::Main => self
                .main
                .read(cx)
                .chart_panels()
                .filter_map(|p| p.read(cx).active_target())
                .collect(),
            Tab::Add(n, b) | Tab::Custom(n, b) => {
                let Some(stack) = self.add_stack(*n, b) else {
                    return;
                };
                stack.read(cx).coins(cx)
            }
        };
        if coins.len() > 1 && *key == Tab::Main {
            self.main.update(cx, |stack, cx| stack.take_markets(cx));
        }
        coins.retain(|coin| coin != target && Some(coin) != previous.as_ref());
        if !coins.is_empty() {
            self.relocate(coins, cx);
        }
    }

    /// The dock order decides which stack takes the displaced coins.
    pub(super) fn relocate(&mut self, coins: Vec<Market>, cx: &mut Context<Self>) {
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
                self.accept_stack(&coins, cx)
            } else {
                view.update(cx, |peer, c| peer.accept_stack(&coins, c))
            };
            if accepted {
                return;
            }
        }
        self.ordinary_tab(coins, cx);
    }

    /// Respect the currently selected market when adding coins to another Main.
    fn accept_stack(&self, coins: &[Market], cx: &mut App) -> bool {
        let main = self.block.is_none()
            || self
                .definition(&Tab::Main)
                .is_some_and(|tab| matches!(tab.coin, CoinRef::Stack));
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
            if let Tab::Add(n, bucket) | Tab::Custom(n, bucket) = key
                && self
                    .definition(key)
                    .is_some_and(|tab| matches!(tab.coin, CoinRef::Stack))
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
