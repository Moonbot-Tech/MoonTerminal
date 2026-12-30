//! Per-instance order book style, market and ordered exchanges.

use std::collections::HashMap;

use gpui::Context;
use moon_core::config::{
    BookKind,
    layout::VenueKey,
    presets::{
        ids::BlockKind,
        sections::blocks::{BlockSettings, BooksBlock, CoinRef, CoreRef, VenueChoice},
    },
};
use rust_i18n::t;

use super::{coin, columns, form::Form};
use crate::{
    panels::ExchangeBooksPanel,
    problem_report::covers::{self, Alias, Kind},
    shell::editor::Editor,
};

/// Preserve the chart-following defaults until this particular book gets an override.
fn defaults() -> BooksBlock {
    BooksBlock {
        style: None,
        coin: CoinRef::Shared,
        venues: None,
    }
}

/// Other instances and the shared exchange directory are read-only here.
pub(super) fn edit(
    e: &mut Editor,
    n: &str,
    change: impl FnOnce(&mut BooksBlock),
    cx: &mut Context<Editor>,
) {
    e.configure(
        n,
        |entry| {
            if let BlockSettings::Books(b) = entry
                .settings
                .get_or_insert_with(|| BlockSettings::Books(defaults()))
            {
                change(b);
            }
        },
        cx,
    );
}

/// The identical two styles are offered on chart tabs and on standalone books.
pub(super) fn styles() -> Vec<(BookKind, String)> {
    vec![
        (
            BookKind::Bars,
            t!("chart.graphics.book_kind_bars").to_string(),
        ),
        (
            BookKind::Ladder,
            t!("chart.graphics.book_kind_ladder").to_string(),
        ),
    ]
}

/// A directory caption can be public even when its adjacent account names are private.
struct Venue<'a> {
    title: String,
    private: bool,
    servers: Vec<&'a moon_core::config::ServerConfig>,
}

/// Merge the block's own choices over saved venue preferences and discover new exchanges last.
/// Disconnected identities keep their order and requested account until they reappear.
fn roster(
    form: &Form<'_>,
    saved: Option<Vec<VenueChoice>>,
) -> (Vec<VenueChoice>, Vec<columns::Label>) {
    let b = form.editor.backend.read(form.cx);
    let group = &form.editor.group;
    let mut prefs = b.layout.book_venues.clone().unwrap_or_default();
    let mut choices = saved.unwrap_or_default();
    let venues = b.session.core_venues();
    let mut connected: HashMap<VenueKey, Venue<'_>> = HashMap::new();
    for server in b.config.servers.iter().filter(|s| &s.group == group) {
        let Some(venue) = venues.get(&server.id) else {
            continue;
        };
        let (key, label) = ExchangeBooksPanel::editor_venue(venue);
        prefs.discover([key.clone()]);
        connected
            .entry(key)
            .or_insert_with(|| Venue {
                title: label,
                private: covers::private_venue(venue),
                servers: Vec::new(),
            })
            .servers
            .push(server);
    }
    prefs.discover(choices.iter().map(|c| c.venue.clone()));
    let captions = ExchangeBooksPanel::editor_captions(&prefs);
    for key in &prefs.order {
        if choices.iter().any(|c| &c.venue == key) {
            continue;
        }
        let core = b
            .layout
            .book_cores(group)
            .iter()
            .find(|p| &p.venue == key)
            .map_or(CoreRef::All, |p| CoreRef::Uid(p.core_uid));
        choices.push(VenueChoice {
            venue: key.clone(),
            core,
            on: !prefs.off.contains(key),
        });
    }
    let names = choices
        .iter()
        .map(|c| {
            if let Some(venue) = connected.get(&c.venue) {
                let (core, cover) = match c.core {
                    CoreRef::Uid(uid) => b
                        .config
                        .servers
                        .iter()
                        .find(|s| s.uid == uid)
                        .map(|s| (s.name.clone(), Some(Kind::Name(Alias::Core(uid)))))
                        .unwrap_or_else(|| (t!("books.venues.gone").to_string(), None)),
                    CoreRef::Active => (t!("dock.twin.active_core").to_string(), None),
                    CoreRef::All => match venue.servers.as_slice() {
                        [s] => (s.name.clone(), Some(Kind::Name(Alias::Core(s.uid)))),
                        list => (
                            list.iter()
                                .map(|s| s.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", "),
                            Some(Kind::Whole),
                        ),
                    },
                };
                columns::Label::Venue {
                    title: venue.title.clone(),
                    private: venue.private,
                    core,
                    cover,
                }
            } else {
                let (title, private) = captions
                    .get(&c.venue)
                    .cloned()
                    .unwrap_or_else(|| (c.venue.exchange.clone(), true));
                columns::Label::Venue {
                    title,
                    private,
                    core: t!("books.venues.gone").to_string(),
                    cover: None,
                }
            }
        })
        .collect();
    (choices, names)
}

/// A copy has its own style. A legacy preference belongs only to the original instance.
pub(super) fn fields(form: &mut Form<'_>) {
    let book = match form.settings() {
        Some(BlockSettings::Books(b)) => b.clone(),
        _ => defaults(),
    };
    let legacy = (form.name == BlockKind::Books.panel_name())
        .then_some(form.editor.record.draft.active_dock().exchange_books)
        .flatten();
    let style = form
        .screen
        .read(form.cx)
        .previews
        .as_ref()
        .and_then(|previews| previews.view(form.name))
        .and_then(|view| view.downcast::<ExchangeBooksPanel>().ok())
        .map_or_else(
            || ExchangeBooksPanel::resolve_kind(book.style.or(legacy), None),
            |panel| panel.read(form.cx).displayed_kind(form.cx),
        );
    coin::field(form, book.coin, |e, n, value, cx| {
        edit(e, n, |b| b.coin = value, cx)
    });
    form.choice(
        "book-kind",
        t!("chart.graphics.book_kind").to_string(),
        style,
        styles(),
        |e, n, value, cx| edit(e, n, |b| b.style = Some(value), cx),
    );
    form.header();
    let (choices, names) = roster(form, book.venues);
    columns::venues(form, choices, names);
}
