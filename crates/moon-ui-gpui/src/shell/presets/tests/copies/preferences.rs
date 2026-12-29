//! Book preferences that do not belong to a saved block override.

use super::*;

/// A label and a venue-only edit must both preserve the dock's style over the chart default.
#[test]
fn named_book_inherits_the_saved_style() {
    run(
        concat!(module_path!(), "::named_book_inherits_the_saved_style"),
        |t| {
            let mode = PresetMode::Manual;
            let mut tree = row(&[FIRST, BOOK]);
            let mut blocks = charts(mode);
            blocks.entries.insert(
                BOOK.into(),
                BlockEntry {
                    label: Some("Pair".into()),
                    ..Default::default()
                },
            );
            for kind in [BookKind::Ladder, BookKind::Bars, BookKind::Ladder] {
                tree.exchange_books = Some(kind);
                choose(t, mode, &tree, blocks.clone());
                let book = books(t).remove(0);
                assert_eq!(
                    book.read_with(&t.cx, |p, _| p.projected_book().0),
                    kind == BookKind::Bars
                );
                blocks.entries.get_mut(BOOK).unwrap().settings =
                    Some(BlockSettings::Books(BooksBlock {
                        style: None,
                        coin: CoinRef::Shared,
                        venues: Some(vec![]),
                    }));
            }
        },
    );
}

/// An exchange discovered by a copy must not cause another full projection on every timer tick.
#[test]
fn quiet_copy_reuses_its_catalog_after_discovery() {
    run(
        concat!(
            module_path!(),
            "::quiet_copy_reuses_its_catalog_after_discovery"
        ),
        |t| {
            let mode = PresetMode::Manual;
            choose(t, mode, &row(&[FIRST, BOOK2]), charts(mode));
            let book = books(t).remove(0);
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.book_venues = Some(Default::default());
            });
            let poll = |t: &mut Terminal| book.update(&mut t.cx, |p, c| p.poll_chooser(c));
            let first = poll(t);
            assert_eq!(first, poll(t));
            let order = book.read_with(&t.cx, |p, _| p.projected_book().1);
            assert!(order.len() >= 2);
            t.backend.update(&mut t.cx, |b, _| {
                let prefs = b.layout.book_venues.as_mut().unwrap();
                assert!(prefs.order.is_empty());
                prefs.order.push(moon_core::config::layout::VenueKey {
                    exchange: "99:0".into(),
                    spot: false,
                });
            });
            let changed = poll(t);
            assert_ne!(changed, first);
            assert_eq!(
                book.read_with(&t.cx, |p, _| p.projected_book().1[0].clone()),
                "99:0"
            );
            assert_eq!(poll(t), changed);
        },
    );
}

/// Read-only journals keep edits in this session without dirtying the journal or global layout.
#[test]
fn read_only_copy_retains_style_venues_and_core() {
    run(
        concat!(
            module_path!(),
            "::read_only_copy_retains_style_venues_and_core"
        ),
        |t| {
            let mode = PresetMode::Manual;
            choose(t, mode, &row(&[FIRST, BOOK2]), charts(mode));
            let book = books(t).remove(0);
            let mut order = book.read_with(&t.cx, |p, _| p.projected_book().1);
            order.reverse();
            let layout = t.backend.update(&mut t.cx, |b, _| {
                b.presets_writable = false;
                b.presets_dirty = false;
                b.layout.book_venues.clone()
            });
            book.update(&mut t.cx, |p, c| p.edit_copy(c));
            t.settle();
            book.update(&mut t.cx, |p, c| p.probe_book(c));
            assert_eq!(
                book.read_with(&t.cx, |p, _| p.projected_book()),
                (false, order)
            );
            t.backend.read_with(&t.cx, |b, _| {
                assert!(!b.presets_dirty);
                assert_eq!(b.layout.book_venues, layout);
                let Some(BlockSettings::Books(settings)) =
                    b.block(GROUP, BOOK2).and_then(|e| e.settings.as_ref())
                else {
                    panic!("missing session settings");
                };
                assert_eq!(settings.style, Some(BookKind::Ladder));
                let selected = settings
                    .venues
                    .as_ref()
                    .unwrap()
                    .iter()
                    .find(|v| v.venue.exchange == "3:0")
                    .unwrap();
                assert!(!selected.on);
                assert_eq!(selected.core, CoreRef::Uid(3));
            });
        },
    );
}
