//! A copy owns its overrides. Unspecified venues and picks follow the layout.

use gpui::Context;
use moon_core::config::layout::BookVenues;
use moon_core::config::presets::sections::blocks::{
    BlockSettings, BooksBlock, CoinRef, CoreRef, VenueChoice,
};
use moon_core::session::CoreId;
use std::collections::HashMap;

use super::{ExchangeBooksPanel, VenueKey, venues};
use crate::Backend;

/// Resolve both components together so a press sees the same choices as a render.
pub(super) struct Preferences {
    pub venues: Option<BookVenues>,
    pub picks: HashMap<VenueKey, CoreId>,
}

impl ExchangeBooksPanel {
    /// Only the bare book can be present in a legacy dock, and a fixed coin never follows Main.
    pub(crate) fn follows_legacy_strip(b: &Backend, group: &str) -> bool {
        !matches!(
            b.block(group, Self::NAME).and_then(|e| e.settings.as_ref()),
            Some(BlockSettings::Books(BooksBlock {
                coin: CoinRef::Fixed(_),
                ..
            }))
        )
    }

    /// Even a label-only entry or empty preview masks shared preference writes.
    pub(super) fn owns_settings(&self, b: &Backend) -> bool {
        self.preview.is_some()
            || self.name != Self::NAME
            || b.block(&self.group, &self.name).is_some()
    }

    /// The local AUTO entry shadows the shared entry as a whole.
    pub(super) fn settings<'a>(&'a self, b: &'a Backend) -> Option<&'a BooksBlock> {
        let entry = match &self.preview {
            Some(block) => block.settings_source(b),
            None => b.block(&self.group, &self.name),
        };
        match entry?.settings.as_ref()? {
            BlockSettings::Books(books) => Some(books),
            _ => None,
        }
    }

    /// Keep a symbolic core choice unless the user explicitly picks a particular account.
    pub(super) fn preferences(&self, b: &Backend) -> Preferences {
        let mut saved = b.layout.book_venues.clone();
        let mut picks = venues::picks(b.layout.book_cores(&self.group), &b.config.servers);
        if let Some(choices) = self.settings(b).and_then(|s| s.venues.as_ref()) {
            let prefs = saved.get_or_insert_default();
            let rest = std::mem::take(&mut prefs.order);
            for choice in choices {
                let key = &choice.venue;
                prefs.order.push(key.clone());
                prefs.off.retain(|v| v != key);
                if !choice.on {
                    prefs.off.push(key.clone());
                }
                let core = match choice.core {
                    CoreRef::Uid(uid) => {
                        b.config.servers.iter().find(|s| s.uid == uid).map(|s| s.id)
                    }
                    CoreRef::Active => b.active_trade_core(&self.group),
                    CoreRef::All => None,
                };
                if let Some(core) = core {
                    picks.insert(key.clone(), core);
                }
            }
            prefs.discover(rest);
        }
        Preferences {
            venues: saved,
            picks,
        }
    }

    /// Seed the first edit without promoting the layout's unrelated fields into this block.
    pub(super) fn edit_settings(
        &self,
        b: &mut Backend,
        cx: &mut Context<Backend>,
        edit: impl FnOnce(&mut BooksBlock),
    ) {
        if self.preview.is_some() {
            return;
        }
        b.edit_block(
            &self.group,
            &self.name,
            |entry| {
                let settings = entry
                    .settings
                    .get_or_insert(BlockSettings::Books(BooksBlock {
                        style: None,
                        coin: CoinRef::Shared,
                        venues: None,
                    }));
                if let BlockSettings::Books(books) = settings {
                    edit(books);
                }
            },
            cx,
        );
    }

    /// Reordering and visibility edits preserve saved picks, including absent venues.
    pub(super) fn save_choices(
        &self,
        b: &mut Backend,
        cx: &mut Context<Backend>,
        prefs: &BookVenues,
        picked: Option<(&VenueKey, u64)>,
    ) {
        self.edit_settings(b, cx, |books| {
            let old = books.venues.take().unwrap_or_default();
            books.venues = Some(
                prefs
                    .order
                    .iter()
                    .map(|venue| {
                        let core = picked
                            .filter(|(key, _)| *key == venue)
                            .map(|(_, uid)| CoreRef::Uid(uid))
                            .or_else(|| {
                                old.iter()
                                    .find(|c| &c.venue == venue)
                                    .map(|c| c.core.clone())
                            })
                            .unwrap_or(CoreRef::All);
                        VenueChoice {
                            venue: venue.clone(),
                            core,
                            on: !prefs.off.contains(venue),
                        }
                    })
                    .collect(),
            );
        });
    }
}
