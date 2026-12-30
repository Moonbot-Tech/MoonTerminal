//! Resolve one painted neighbour for data, chart appearance and press validation.

use gpui::{App, Bounds, Entity, EntityId, Pixels, WeakEntity};
use moon_core::config::presets::sections::blocks::CoinRef;
use moon_core::session::CoreId;
use std::cmp::Reverse;
use std::rc::Rc;

use super::{ExchangeBooksPanel, alignment::Band};
use crate::chart_tabs::ChartTabs;

type Market = (CoreId, String);

/// Only preview strips have stable markets between edits. Live slots hold a weak handle
/// and contribute their current market and venue exclusions when a book polls.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Charts {
    slots: Vec<(WeakEntity<ChartTabs>, Option<Market>)>,
    drawn: Vec<Market>,
}

impl Charts {
    /// Share the scene's snapshot until the first live strip contributes to this poll.
    fn sample(self: &Rc<Self>, cx: &App) -> Rc<Self> {
        let mut sample = self.clone();
        for (index, (weak, _)) in self.slots.iter().enumerate() {
            let Some(chart) = weak.upgrade() else {
                continue;
            };
            let view = chart.read(cx);
            if !view.is_preview() {
                let current = Rc::make_mut(&mut sample);
                current.slots[index].1 = view.scene_market(cx);
                current.drawn.extend(view.drawn_books(cx));
            }
        }
        sample
    }
}

/// The host identity remains part of the order address even without an aligned axis.
#[derive(Default)]
pub(super) struct Source {
    pub host: Option<Entity<ChartTabs>>,
    pub target: Option<(CoreId, String)>,
    pub band: Option<Band>,
    aligned: bool,
    scene: Option<Rc<Charts>>,
}

impl Source {
    /// Exclude the venues drawn in this scene, even when it contains no charts at all.
    pub(super) fn drawn<'a>(&'a self, b: &'a crate::Backend, group: &str) -> &'a [Market] {
        self.scene
            .as_ref()
            .map_or_else(|| b.chart_books(group), |scene| scene.drawn.as_slice())
    }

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
    /// Resolve all the visible draft charts once, after every panel has been rebound.
    pub(crate) fn set_scene_charts(
        books: Vec<Entity<Self>>,
        charts: &[WeakEntity<ChartTabs>],
        cx: &mut App,
    ) {
        if books.is_empty() {
            return;
        }
        let mut scene = Charts::default();
        for chart in charts {
            let Some(view) = chart.upgrade() else {
                continue;
            };
            let view = view.read(cx);
            let market = if view.is_preview() {
                scene.drawn.extend(view.drawn_books(cx));
                view.scene_market(cx)
            } else {
                None
            };
            scene.slots.push((chart.clone(), market));
        }
        let scene = Rc::new(scene);
        for book in books {
            book.update(cx, |b, c| {
                if b.scene_charts.as_deref() != Some(scene.as_ref()) {
                    b.scene_charts = Some(scene.clone());
                    b.catalog_dirty = true;
                }
                if b.catalog_dirty || b.source_changed(&b.source(c)) {
                    b.poll(c);
                }
            });
        }
    }

    /// Rank both live and draft neighbours by the length of their shared edge.
    fn adjacent<T>(
        &self,
        charts: impl Iterator<Item = (Entity<ChartTabs>, T)>,
        cx: &App,
    ) -> Option<(Entity<ChartTabs>, T)> {
        let book = self.areas.body.bounds();
        charts
            .filter_map(|(view, state)| {
                let slot = view.read(cx).book_slot.get();
                let right = neighbour(slot, book, self.device_scale)?;
                let overlap = slot.bottom().min(book.bottom()) - slot.top().max(book.top());
                Some(((right, Reverse(overlap)), view, state))
            })
            .min_by_key(|(key, _, _)| *key)
            .map(|(_, view, state)| (view, state))
    }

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
        let hosts = b
            .preset_charts
            .get(&self.group)
            .filter(|_| self.preview.is_none());
        // A traditional floating book still follows its primary. A docked book belongs to
        // the native coordinate space where it was built, including before its first draw.
        let window = self
            .host_window
            .filter(|_| self.dock.is_some())
            .or_else(|| b.group_window_id(&self.group));
        let local = hosts.is_some_and(|h| {
            h.live_in(window).nth(1).is_some()
                || window.is_some_and(|id| b.preset_windows.live.contains_key(&id))
                || h.live()
                    .any(|(_, state)| state.window.map(|w| w.window_id()) != window)
        });
        let fixed = match self.settings(b).map(|s| &s.coin) {
            Some(CoinRef::Fixed(market)) => Some(market),
            _ => None,
        };
        let beside = hosts
            .filter(|_| (local || fixed.is_some()) && self.dock.is_some())
            .and_then(|hosts| {
                self.adjacent(
                    hosts
                        .live_in(window)
                        .filter(|(_, s)| s.visible)
                        .filter_map(|(_, state)| Some((state.view.as_ref()?.upgrade()?, state))),
                    cx,
                )
            });
        let mut adjacent = beside.is_some();
        let scene = self
            .scene_charts
            .as_ref()
            .map(|charts| charts.sample(cx))
            .or_else(|| {
                let hosts = hosts.filter(|_| local && !b.preset_windows.live.is_empty())?;
                Some(Rc::new(Charts {
                    slots: Vec::new(),
                    drawn: hosts
                        .live_in(window)
                        .flat_map(|(_, state)| state.books.iter().cloned())
                        .collect(),
                }))
            });
        let (host, target, aligned) = if self.preview.is_some() {
            let charts = || {
                scene
                    .iter()
                    .flat_map(|scene| &scene.slots)
                    .filter_map(|(view, market)| Some((view.upgrade()?, market)))
            };
            let neighbour = self.adjacent(charts(), cx);
            adjacent = neighbour.is_some();
            let (host, target) = neighbour
                .or_else(|| charts().find(|(_, market)| market.is_some()))
                .unzip();
            (host, target.cloned().flatten(), adjacent)
        } else if let Some((view, state)) = beside {
            let market = match &state.tab {
                Some(tab) => tab.books.clone(),
                None => state.target.clone(),
            };
            (Some(view), market, true)
        } else if local {
            let pane = hosts.and_then(|h| {
                h.active_in(window).or_else(|| {
                    h.live_in(window)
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
                scene,
                target: b
                    .active_trade_core(&self.group)
                    .map(|core| (core, market.clone())),
                ..Source::default()
            };
        }
        let band = if aligned && (self.dock.is_some() || self.preview.is_some()) {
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
            scene,
        }
    }
}

#[cfg(test)]
mod tests;
