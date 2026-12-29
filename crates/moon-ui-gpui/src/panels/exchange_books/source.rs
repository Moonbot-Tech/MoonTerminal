//! Resolve one painted neighbour for data, chart appearance and press validation.

use gpui::{App, Bounds, Entity, EntityId, Pixels};
use moon_core::config::presets::sections::blocks::CoinRef;
use moon_core::session::CoreId;
use std::cmp::Reverse;

use super::{ExchangeBooksPanel, alignment::Band};
use crate::chart_tabs::ChartTabs;

/// The host identity remains part of the order address even without an aligned axis.
#[derive(Default)]
pub(super) struct Source {
    pub host: Option<Entity<ChartTabs>>,
    pub target: Option<(CoreId, String)>,
    pub band: Option<Band>,
    aligned: bool,
}

impl Source {
    /// Compare the actual strip, including after replacement under an unchanged block name.
    pub fn id(&self) -> Option<(EntityId, bool)> {
        self.host
            .as_ref()
            .map(|view| (view.entity_id(), self.aligned))
    }

    /// Avoid copying the selected token for the quiet-tick comparison.
    pub fn target_ref(&self) -> Option<(CoreId, &str)> {
        self.target
            .as_ref()
            .map(|(core, market)| (*core, market.as_str()))
    }
}

/// MoonUI snaps the two inside edges independently to the device grid.
fn neighbour(slot: Bounds<Pixels>, book: Bounds<Pixels>, scale: f32) -> Option<bool> {
    const HANDLE: f32 = 6.;
    const BORDER: f32 = 1.;
    if slot.is_empty()
        || book.is_empty()
        || slot.bottom() <= book.top()
        || book.bottom() <= slot.top()
    {
        return None;
    }
    let right = slot.left() >= book.right();
    let gap = if right {
        slot.left() - book.right()
    } else {
        book.left() - slot.right()
    };
    let limit = HANDLE + 2. * (BORDER + scale.recip());
    (0.0..=limit).contains(&f32::from(gap)).then_some(right)
}

impl ExchangeBooksPanel {
    /// A host switch invalidates even a row whose market did not change.
    pub(super) fn source_changed(&self, source: &Source) -> bool {
        self.catalog.target_changed(source.target_ref())
            || self
                .model
                .instrument
                .as_ref()
                .is_some_and(|i| i.host != source.id())
    }

    /// Prefer the longest shared edge on the left, then the right. A fixed book
    /// keeps the host for style even when its own coin needs an independent axis.
    pub(super) fn source(&self, cx: &App) -> Source {
        let Some(backend) = self.backend.upgrade() else {
            return Source::default();
        };
        let b = backend.read(cx);
        let hosts = b.preset_charts.get(&self.group);
        let multiple = hosts.is_some_and(|h| h.live().nth(1).is_some());
        let fixed = match self.settings(b).map(|s| &s.coin) {
            Some(CoinRef::Fixed(market)) => Some(market),
            _ => None,
        };
        let book = self.areas.body.bounds();
        let beside = hosts
            .filter(|_| (multiple || fixed.is_some()) && self.dock.is_some())
            .and_then(|hosts| {
                hosts
                    .live()
                    .filter(|(_, s)| s.visible)
                    .filter_map(|(_, state)| {
                        let view = state.view.as_ref()?.upgrade()?;
                        let slot = view.read(cx).book_slot.get();
                        let right = neighbour(slot, book, self.device_scale)?;
                        let overlap = slot.bottom().min(book.bottom()) - slot.top().max(book.top());
                        Some(((right, Reverse(overlap)), view, state))
                    })
                    .min_by_key(|(key, _, _)| *key)
            });
        let adjacent = beside.is_some();
        let (host, target, aligned) = if let Some((_, view, state)) = beside {
            let market = match &state.tab {
                Some(tab) => tab.books.clone(),
                None => state.target.clone(),
            };
            (Some(view), market, true)
        } else if multiple {
            let pane = hosts.and_then(|h| {
                h.active().or_else(|| {
                    h.live()
                        .filter(|(_, s)| s.visible)
                        .find_map(|(_, s)| s.panes.first())
                })
            });
            let host = pane.and_then(|p| hosts?.named(&p.host));
            (host, pane.map(|p| p.market.clone()), false)
        } else {
            let host = hosts.and_then(|h| h.upgrade());
            let target = b
                .books_target_ref(&self.group)
                .map(|(core, market)| (core, market.to_owned()));
            (host, target, true)
        };
        if let Some(market) = fixed
            && (!adjacent || target.as_ref().is_none_or(|p| p.1 != *market))
        {
            return Source {
                host,
                target: b
                    .active_trade_core(&self.group)
                    .map(|core| (core, market.clone())),
                ..Source::default()
            };
        }
        let band = if aligned && self.dock.is_some() {
            host.as_ref().and_then(|view| {
                let (core, market) = target.as_ref()?;
                let (slot, scale, axis) = view.read(cx).book_axis(*core, market, cx)?;
                Band::beside(slot, self.scroll.bounds(), axis, scale, cx)
            })
        } else {
            None
        };
        Source {
            host,
            target,
            band,
            aligned,
        }
    }
}

#[cfg(test)]
mod tests;
