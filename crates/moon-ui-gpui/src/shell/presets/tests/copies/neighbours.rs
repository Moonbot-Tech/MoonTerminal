//! Dock geometry, fixed markets and fallback after a neighbouring chart disappears.

use super::*;

/// The first chart in dock order shares much less of the book's height than the second.
#[test]
fn stacked_neighbours_use_the_longer_edge() {
    run(
        concat!(module_path!(), "::stacked_neighbours_use_the_longer_edge"),
        |t| {
            let mode = PresetMode::Manual;
            let mut tree = row(&[FIRST, BOOK]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                unreachable!()
            };
            children[0].0 = PresetNode::Split {
                axis: Axis::Vertical,
                children: vec![(panel(FIRST), Some(0.25)), (panel(OTHER), None)],
                fixed_px: None,
            };
            choose(t, mode, &tree, charts(mode));
            let book = books(t).remove(0);
            assert_eq!(
                book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                Some((2, B.into()))
            );
            let press = book.read_with(&t.cx, |p, _| p.painted_buy(3));
            take_sent_core_commands();
            assert!(book.update(&mut t.cx, press));
            accepted(B);
        },
    );
}

/// A remembered pane behind another tab cannot leave an isolated book blank or own its next buy.
#[test]
fn separated_book_replaces_a_covered_rest() {
    run(
        concat!(module_path!(), "::separated_book_replaces_a_covered_rest"),
        |t| {
            let mode = PresetMode::Manual;
            let mut tree = row(&[FIRST, OTHER, "Orders", BOOK]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                unreachable!()
            };
            children[1].0 = PresetNode::Tabs {
                panels: vec![OTHER.into(), "Report".into()],
                active: Some(OTHER.into()),
            };
            choose(t, mode, &tree, charts(mode));
            t.backend.update(&mut t.cx, |b, _| {
                let hosts = b.preset_charts.get_mut(GROUP).unwrap();
                hosts.rested = Some(hosts.by_name[OTHER].panes[0].clone());
            });
            let book = books(t).remove(0);
            let old = book.read_with(&t.cx, |p, _| p.painted_buy(3));
            t.act(|s, w, c| {
                s.dock
                    .update(c, |d, c| d.activate_panel_by_name("Report", w, c))
            });
            take_sent_core_commands();
            assert!(!book.update(&mut t.cx, old));
            assert!(take_sent_core_commands().is_empty());
            let (target, _, aligned) = book.update(&mut t.cx, |p, c| p.probe_book(c));
            assert_eq!(target, Some((1, A.into())));
            assert!(!aligned);
            let press = book.read_with(&t.cx, |p, _| p.painted_buy(3));
            assert!(book.update(&mut t.cx, press));
            accepted(A);
        },
    );
}

/// A different coin borrows only the adjacent chart's Bars style, never its scale or account.
#[test]
fn fixed_book_keeps_its_neighbours_style() {
    run(
        concat!(module_path!(), "::fixed_book_keeps_its_neighbours_style"),
        |t| {
            let mode = PresetMode::Manual;
            let mut blocks = charts(mode);
            blocks.entries.insert(
                BOOK2.into(),
                BlockEntry {
                    settings: Some(BlockSettings::Books(BooksBlock {
                        style: None,
                        coin: CoinRef::Fixed(B.into()),
                        venues: None,
                    })),
                    ..Default::default()
                },
            );
            choose(t, mode, &row(&[FIRST, BOOK2]), blocks);
            t.backend
                .update(&mut t.cx, |b, _| b.set_active_trade_core(GROUP, 3));
            let book = books(t).remove(0);
            let (target, _, aligned) = book.update(&mut t.cx, |p, c| p.probe_book(c));
            assert_eq!(target, Some((3, B.into())));
            assert!(!aligned);
            assert!(book.read_with(&t.cx, |p, _| p.projected_book().0));
        },
    );
}

/// Resting on the same token across a table must not substitute that chart's account.
#[test]
fn fixed_book_only_borrows_a_matching_neighbours_core() {
    run(
        concat!(
            module_path!(),
            "::fixed_book_only_borrows_a_matching_neighbours_core"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let mut blocks = charts(mode);
            blocks.entries.insert(
                BOOK.into(),
                BlockEntry {
                    settings: Some(BlockSettings::Books(BooksBlock {
                        style: None,
                        coin: CoinRef::Fixed(B.into()),
                        venues: None,
                    })),
                    ..Default::default()
                },
            );
            for (layout, expected) in [
                (row(&[FIRST, OTHER, "Orders", BOOK]), 3),
                (row(&[FIRST, BOOK, OTHER]), 3),
                (row(&[FIRST, OTHER, BOOK]), 2),
            ] {
                choose(t, mode, &layout, blocks.clone());
                let book = books(t).remove(0);
                for name in [OTHER, FIRST] {
                    t.backend.update(&mut t.cx, |b, _| {
                        b.set_active_trade_core(GROUP, 3);
                        let hosts = b.preset_charts.get_mut(GROUP).unwrap();
                        hosts.rested = Some(hosts.by_name[name].panes[0].clone());
                    });
                    assert_eq!(
                        book.update(&mut t.cx, |p, c| p.probe_book(c)).0,
                        Some((expected, B.into()))
                    );
                }
            }
        },
    );
}
