//! Resolve one painted neighbour for data, chart appearance and press validation.

use gpui::{App, Bounds, Entity, EntityId, Pixels};
use moon_core::config::presets::sections::blocks::CoinRef;
use moon_core::session::CoreId;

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

/// Dock siblings have a six-pixel divider and a one-pixel border on each slot.
fn neighbour(slot: Bounds<Pixels>, book: Bounds<Pixels>) -> Option<bool> {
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
    (0.0..=8.0).contains(&f32::from(gap)).then_some(right)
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

    /// Multiple strips choose by drawn edge first. A lone strip retains the legacy target.
    pub(super) fn source(&self, cx: &App) -> Source {
        let Some(backend) = self.backend.upgrade() else {
            return Source::default();
        };
        let b = backend.read(cx);
        let hosts = b.preset_charts.get(&self.group);
        let multiple = hosts.is_some_and(|h| h.live().nth(1).is_some());
        let book = self.areas.body.bounds();
        let beside = hosts
            .filter(|_| multiple && self.dock.is_some())
            .and_then(|hosts| {
                hosts
                    .live()
                    .filter(|(_, s)| s.visible)
                    .filter_map(|(_, state)| {
                        let view = state.view.as_ref()?.upgrade()?;
                        let edge = neighbour(view.read(cx).book_slot.get(), book)?;
                        Some((edge, view, state))
                    })
                    .min_by_key(|(right, _, _)| *right)
            });
        let (host, mut target, aligned) = if let Some((_, view, state)) = beside {
            let market = match &state.tab {
                Some(tab) => tab.books.clone(),
                None => state.target.clone(),
            };
            (Some(view), market, true)
        } else {
            let host = hosts.and_then(|h| {
                if multiple {
                    h.named(&h.active()?.host)
                } else {
                    h.upgrade()
                }
            });
            let target = if multiple && host.is_none() {
                None
            } else {
                b.books_target_ref(&self.group)
                    .map(|(core, market)| (core, market.to_owned()))
            };
            (host, target, !multiple)
        };
        if let Some(CoinRef::Fixed(market)) = self.settings(b).map(|s| &s.coin) {
            target = target
                .as_ref()
                .map(|p| p.0)
                .or_else(|| b.active_trade_core(&self.group))
                .map(|core| (core, market.clone()));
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
