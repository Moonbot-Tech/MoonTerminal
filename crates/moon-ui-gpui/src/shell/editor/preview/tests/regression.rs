//! Cross-panel regressions driven through the editor's scene boundary.

pub(super) mod covered;
mod report;

use super::*;
use crate::{
    chart_tabs::ChartTabs,
    panels::{ExchangeBooksPanel, OrdersPanel},
};
use moon_core::config::presets::{PresetNode, PresetTopology};

thread_local! {
    /// Count calls to the factory rather than the number of views left after reconciliation.
    static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Observe the factory on this window's test thread.
pub(in crate::shell::editor::preview) fn record_build() {
    BUILDS.set(BUILDS.get() + 1);
}

/// Paint the selected card without asking for another plan on subsequent frames.
fn paint(t: &mut Terminal, slot: &Entity<Slot>, view: Option<AnyView>) {
    slot.update(&mut t.cx, |s, cx| {
        s.panel = view;
        cx.notify();
    });
    t.settle();
}

/// Open a scene over a real window and resolve the initial card identities.
fn mount(t: &mut Terminal, d: &Draft) -> Previews {
    t.with_shell(|s, w, cx| {
        let mut p = Previews::new(s, cx);
        p.sync_draft(d, w, cx);
        p
    })
}

/// A scene can outlive a live dock view between the last plan and the next paint.
#[test]
fn the_scene_cannot_retain_a_retired_live_view() {
    run(
        concat!(
            module_path!(),
            "::the_scene_cannot_retain_a_retired_live_view"
        ),
        |t, _| {
            use super::super::{Source, Wanted};
            let backend = t.backend.clone();
            let (p, live) = t.with_shell(|s, w, cx| {
                let live = cx.new(|cx| OrdersPanel::new(backend, GROUP.into(), w, cx));
                let mut p = Previews::new(s, cx);
                p.mount(
                    Wanted {
                        name: "Orders".into(),
                        kind: K::Orders,
                        visible: true,
                        source: Source::Live(live.clone().into()),
                    },
                    w,
                    cx,
                );
                (p, live)
            });
            assert_eq!(p.view("Orders").unwrap().entity_id(), live.entity_id());
            let weak = live.downgrade();
            drop(live);
            t.settle();
            assert!(weak.upgrade().is_none());
            assert!(p.view("Orders").is_none());
        },
    );
}

/// The companion must be live, not another preview that changes only during sync.
#[test]
fn shared_book_polls_its_live_chart_between_edits() {
    run(
        concat!(
            module_path!(),
            "::shared_book_polls_its_live_chart_between_edits"
        ),
        |t, slot| {
            let mut d = draft(&["ChartTabs", "ExchangeBooks"]);
            set(&mut d, K::Books, 1);
            let p = mount(t, &d);
            let live = t.backend.read_with(&t.cx, |b, _| {
                b.preset_charts[GROUP].named("ChartTabs").unwrap()
            });
            assert_eq!(p.view("ChartTabs").unwrap().entity_id(), live.entity_id());
            paint(t, &slot, p.view("ExchangeBooks"));
            let book = p
                .view("ExchangeBooks")
                .unwrap()
                .downcast::<ExchangeBooksPanel>()
                .ok()
                .unwrap();
            let poll = |t: &mut Terminal| book.update(&mut t.cx, |b, c| b.probe_book(c).0);
            assert_eq!(poll(t), Some((1, A.into())));
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.open_on_main_if_authorized(Some(GROUP), (1, B.into()), false));
                cx.notify();
            });
            t.settle();
            assert_eq!(
                live.read_with(&t.cx, |v, cx| v.scene_market(cx)),
                Some((1, B.into()))
            );
            assert_eq!(poll(t), Some((1, B.into())));
            t.settle();
            let books = live.read_with(&t.cx, |v, cx| v.drawn_books(cx));
            assert!(books.contains(&(1, B.into())));
            let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            assert!(visual.debug_bounds("books-title-1").is_none());
            assert!(visual.debug_bounds("books-title-3").is_some());
            assert!(!book.read_with(&t.cx, |b, _| b.has_subscriptions()));
        },
    );
}

/// A scene can remove or replace a book's source without touching the book's own settings.
#[test]
fn unchanged_book_never_follows_a_hidden_live_chart() {
    run(
        concat!(
            module_path!(),
            "::unchanged_book_never_follows_a_hidden_live_chart"
        ),
        |t, slot| {
            let mut d = draft(&["ChartTabs", "ExchangeBooks"]);
            let before = t.backend.read_with(&t.cx, |b, _| stores(b));
            let mut p = mount(t, &d);
            let view = p.view("ExchangeBooks").unwrap();
            paint(t, &slot, Some(view.clone()));
            let book = view.downcast::<ExchangeBooksPanel>().ok().unwrap();
            let poll = |t: &mut Terminal| book.update(&mut t.cx, |b, c| b.probe_book(c).0);
            assert_eq!(poll(t), Some((1, A.into())));
            set(&mut d, K::Chart, 0);
            t.with_shell(|_, w, cx| p.sync_draft(&d, w, cx));
            assert_eq!(poll(t), Some((2, B.into())));
            d.apply(EditOp::Remove("ChartTabs".into()), AREA).unwrap();
            t.with_shell(|_, w, cx| p.sync_draft(&d, w, cx));
            assert_eq!(poll(t), None);
            assert!(!book.read_with(&t.cx, |b, _| b.has_subscriptions()));
            unchanged_stores(t, &before, "book without a scene chart");
        },
    );
}

/// Pinning a coin is independent of the legacy presentation selected for the first book.
#[test]
fn pinned_coin_keeps_the_bare_books_bars() {
    run(
        concat!(module_path!(), "::pinned_coin_keeps_the_bare_books_bars"),
        |t, slot| {
            let mut tree = copies::row(&["ChartTabs", "ExchangeBooks"]);
            tree.exchange_books = Some(BookKind::Bars);
            let mut d = with_layout(tree);
            let mut e = entry(K::Books, 0);
            let Some(S::Books(ref mut books)) = e.settings else {
                unreachable!()
            };
            books.style = None;
            d.apply(
                EditOp::SetBlock {
                    name: "ExchangeBooks".into(),
                    entry: Box::new(e),
                },
                AREA,
            )
            .unwrap();
            let mut p = mount(t, &d);
            paint(t, &slot, p.view("ExchangeBooks"));
            let book = p
                .view("ExchangeBooks")
                .unwrap()
                .downcast::<ExchangeBooksPanel>()
                .ok()
                .unwrap();
            assert_eq!(
                book.update(&mut t.cx, |b, c| b.probe_book(c).0).unwrap().1,
                B
            );
            assert!(
                book.read_with(&t.cx, |b, _| b.projected_book().0),
                "expected Bars"
            );
            // With its neighbour gone the book cannot inherit the chart's matching default.
            d.apply(EditOp::Remove("ChartTabs".into()), AREA).unwrap();
            t.with_shell(|_, w, cx| p.sync_draft(&d, w, cx));
            t.settle();
            assert_eq!(
                p.view("ExchangeBooks").unwrap().entity_id(),
                book.entity_id()
            );
            assert!(
                book.read_with(&t.cx, |b, _| b.projected_book().0),
                "bare book lost Bars without a chart"
            );
        },
    );
}

/// A library drag owns a temporary editor whose draft includes the new card.
fn carry(t: &mut Terminal, scene: &Previews, mut draft: Draft, kind: K) -> (Previews, String) {
    use crate::shell::editor::Editor;
    use moon_core::config::presets::edit::DraftRecord;

    let name = draft.apply(EditOp::Add(kind), AREA).unwrap().name;
    t.with_shell(|s, w, cx| {
        let editor = cx.new(|_| Editor {
            dock: s.dock.entity_id(),
            backend: s.backend.clone(),
            group: s.group.clone(),
            window: w.window_handle(),
            mode: draft.preset().mode,
            name: "Pairs".into(),
            record: DraftRecord {
                draft,
                definition_hash: String::new(),
                import_widened: false,
            },
            area: AREA,
            selected: Some(name.clone()),
            buttons: Default::default(),
            issue: None,
            scale: Default::default(),
            saving: false,
        });
        let mut carried = Previews::new(s, cx);
        for _ in 0..2 {
            carried.sync_one(&editor, &name, scene.charts.clone(), w, cx);
        }
        (carried, name)
    })
}

/// A drag overlay asks for the new card over an already edited scene.
#[test]
fn drag_builds_just_the_carried_card() {
    run(
        concat!(module_path!(), "::drag_builds_just_the_carried_card"),
        |t, _| {
            let changed = &K::ALL[..11];
            let mut tree = copies::row(&[]);
            tree.center = PresetNode::Tabs {
                panels: changed.iter().map(|k| k.panel_name().into()).collect(),
                active: Some("Orders".into()),
            };
            let mut d = with_layout(tree);
            for &k in changed {
                set(&mut d, k, 1);
            }
            let scene = mount(t, &d);
            let before = BUILDS.get();
            let (carried, name) = carry(t, &scene, d, K::News);
            assert!(carried.view(&name).is_some());
            assert!(carried.view("Orders").is_none());
            assert_eq!(BUILDS.get() - before, 1);
        },
    );
}

/// A carried book must use the visible edited chart even when the live dock shows another coin.
#[test]
fn carried_book_tracks_the_scene_without_building_another_chart() {
    run(
        concat!(
            module_path!(),
            "::carried_book_tracks_the_scene_without_building_another_chart"
        ),
        |t, slot| {
            let mut d = draft(&["ChartTabs"]);
            set(&mut d, K::Chart, 0);
            let scene = mount(t, &d);
            let before = BUILDS.get();
            let (carried, name) = carry(t, &scene, d, K::Books);
            paint(t, &slot, carried.view(&name));
            let book = carried
                .view(&name)
                .unwrap()
                .downcast::<ExchangeBooksPanel>()
                .ok()
                .unwrap();
            assert_eq!(
                book.update(&mut t.cx, |b, c| b.probe_book(c).0),
                Some((2, B.into()))
            );
            assert_eq!(BUILDS.get() - before, 1);
            assert!(carried.view("ChartTabs").is_none());
        },
    );
}

/// Unconfigured copies must follow the edited column section while the profile stays live.
#[test]
fn copied_tables_take_columns_from_the_draft() {
    use crate::{panels::ReportPanel, persistence::table_persist};
    run(
        concat!(
            module_path!(),
            "::copied_tables_take_columns_from_the_draft"
        ),
        |t, _| {
            let id = table_persist::report_order_id(GROUP);
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .table_column_order
                    .insert(id.clone(), vec!["buydate".into()]);
                b.layout.table_visible_columns.insert(
                    table_persist::ctx_id("orders-table", false),
                    vec!["core".into()],
                );
            });
            let mut d = draft(&["Orders~copy", "Report~copy"]);
            let mut reset = d.start().clone();
            reset.insert(
                "columns".into(),
                json!({
                    "orders":{"order":["size","core"],"visible":["size"]},
                    "report":{"order":["coin","buydate"],"visible":["coin"]}
                }),
            );
            d.apply(EditOp::Replace(reset), AREA).unwrap();
            let scene = mount(t, &d);
            let orders = scene
                .view("Orders~copy")
                .unwrap()
                .downcast::<OrdersPanel>()
                .ok()
                .unwrap();
            let report = scene
                .view("Report~copy")
                .unwrap()
                .downcast::<ReportPanel>()
                .ok()
                .unwrap();
            t.cx.update(|cx| {
                assert_eq!(orders.read(cx).painted_keys(), ["size"]);
                assert_eq!(report.read(cx).painted_keys(), ["coin"]);
                let orders = orders.read(cx).table_state();
                let report = report.read(cx).table_state();
                assert_eq!(
                    orders.read(cx).column_order.first().map(|k| k.as_ref()),
                    Some("size")
                );
                assert_eq!(
                    report.read(cx).column_order.first().map(|k| k.as_ref()),
                    Some("coin")
                );
                assert_eq!(
                    t.backend.read(cx).layout.table_column_order[&id],
                    ["buydate"]
                );
            });
        },
    );
}

/// A real duplicate needs the original Custom set, but the divider never edits that mapping.
#[test]
fn divider_motion_does_not_export_sections() {
    run(
        concat!(module_path!(), "::divider_motion_does_not_export_sections"),
        |t, _| {
            let mut d = draft(&["ChartTabs", "Orders"]);
            set(&mut d, K::Chart, 2);
            let copy = d
                .apply_with_sets(EditOp::Duplicate("ChartTabs".into()), AREA, |_| {
                    Some(100_009)
                })
                .unwrap();
            let mut p = mount(t, &d);
            let id = p.view(&copy.name).unwrap().entity_id();
            let before = Draft::section_reads_for_test();
            for x in [600., 620., 650., 680.] {
                d.continue_resize(vec![], 0, x, AREA).unwrap();
                t.with_shell(|_, w, cx| p.sync_draft(&d, w, cx));
                assert_eq!(p.view(&copy.name).unwrap().entity_id(), id);
            }
            assert_eq!(Draft::section_reads_for_test() - before, 0);
        },
    );
}

/// Check the arrangement before rendering, so a regression never contacts the public service.
#[test]
fn empty_preview_skips_crowd_statistics() {
    run(
        concat!(module_path!(), "::empty_preview_skips_crowd_statistics"),
        |t, slot| {
            use moon_core::config::layout::EmptyBlock;
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.main_empty_minute = Some(true);
                b.layout.main_empty_traders = Some(true);
                b.layout.main_empty_coins = Some(true);
            });
            let mut d = draft(&["ChartTabs"]);
            let mut e = entry(K::Chart, 0);
            let Some(S::Chart(ref mut chart)) = e.settings else {
                unreachable!()
            };
            chart.tabs[0].core = CoreRef::Uid(9999);
            d.apply(
                EditOp::SetBlock {
                    name: "ChartTabs".into(),
                    entry: Box::new(e),
                },
                AREA,
            )
            .unwrap();
            let p = mount(t, &d);
            let strip = p
                .view("ChartTabs")
                .unwrap()
                .downcast::<ChartTabs>()
                .ok()
                .unwrap();
            assert!(
                strip
                    .read_with(&t.cx, |v, cx| v.first_main_chart(cx))
                    .is_none()
            );
            let (blocks, leased) = strip.read_with(&t.cx, |v, cx| v.empty_cover(cx));
            assert!(!leased);
            assert_eq!(blocks, [EmptyBlock::Logo]);
            paint(t, &slot, p.view("ChartTabs"));
            assert!(!strip.read_with(&t.cx, |v, cx| v.empty_cover(cx).1));
        },
    );
}
