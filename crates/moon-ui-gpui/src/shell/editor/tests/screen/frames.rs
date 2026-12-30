//! Pointer samples must reuse the editor's last accepted data and its gesture-local previews.

use super::*;

/// The drag overlay must pass the scene's actual chart handles to the single carried book.
#[test]
fn dragged_books_follow_the_scene_chart() {
    use crate::panels::ExchangeBooksPanel;
    use std::{cell::RefCell, rc::Rc};
    run(
        concat!(module_path!(), "::dragged_books_follow_the_scene_chart"),
        |t| {
            let mut blocks = copies::charts(PresetMode::Manual);
            let second = blocks.entries.remove("ChartTabs~copy").unwrap();
            let ed = attach(t, PresetMode::Manual, copies::row(&["ChartTabs"]));
            // An unchanged block borrows the live chart. Give the preview its own market.
            ed.update(&mut t.cx, |e, cx| {
                e.apply(
                    EditOp::SetBlock {
                        name: "ChartTabs".into(),
                        entry: Box::new(second),
                    },
                    cx,
                )
                .unwrap();
            });
            t.settle();
            let mut v = view(t);
            let books = Rc::new(RefCell::new(Vec::new()));
            let seen = books.clone();
            let _watch = t.cx.update(|app| {
                app.observe_new::<ExchangeBooksPanel>(move |_, _, c| {
                    seen.borrow_mut().push(c.weak_entity())
                })
            });
            let from = rect(&mut v, "editor-card-ExchangeBooks").center();
            let to = rect(&mut v, "editor-block-ChartTabs").center();
            drag(&mut v, from, to);
            t.settle();
            rect(&mut v, "editor-flyer");
            assert_eq!(books.borrow().len(), 1);
            let book = books.borrow()[0].upgrade().unwrap();
            assert_eq!(
                book.update(&mut t.cx, |b, c| b.probe_book(c).0),
                Some((2, "XBETAUSDT".into()))
            );
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
        },
    );
}

/// A catalogue arriving while typing must refresh the open query only.
#[test]
fn catalogue_refreshes_open_search() {
    run(
        concat!(module_path!(), "::catalogue_refreshes_open_search"),
        |t| {
            let _ed = attach(t, PresetMode::Manual, copies::row(&["ChartTabs", "Orders"]));
            let mut v = view(t);
            click(&mut v, "editor-block-ChartTabs");
            t.settle();
            click(&mut v, "editor-field-coin");
            t.settle();
            click(&mut v, "editor-market-input");
            v.simulate_input("x");
            t.settle();
            assert_eq!(SEARCHES.get(), 1);
            let revision = t
                .backend
                .read_with(&t.cx, |b, _| b.market_catalog_revision());
            revision.update(&mut t.cx, |_, cx| cx.notify());
            t.settle();
            assert_eq!(SEARCHES.get(), 2);
            click(&mut v, "editor-block-Orders");
            t.settle();
            revision.update(&mut t.cx, |_, cx| cx.notify());
            t.settle();
            assert_eq!(SEARCHES.get(), 2);
        },
    );
}
use crate::shell::editor::tests::{CARRIED, DECODE, SEARCHES, SYNCS};
use moon_core::config::{
    DetectViewCfg,
    presets::sections::{
        chart_view::ChartViews, columns::ColumnsSection, lite::LiteSectionPayload,
    },
};

/// A draft changes header fit and toolbar visibility independently of the installed
/// configuration. No refresh or clock tick should be needed to see either Undo.
#[test]
fn draft_label_and_lite_controls_follow_undo_without_an_idle_repaint() {
    run(
        concat!(
            module_path!(),
            "::draft_label_and_lite_controls_follow_undo_without_an_idle_repaint"
        ),
        |t| {
            moon_core::util::time::pin_clock(fixtures::EPOCH_MS);
            let ed = attach(t, PresetMode::Manual, copies::row(&["Orders"]));
            let mut v = view(t);
            let label = |v: &mut VisualTestContext| rect(v, "header-preset-pill-label").size.width;
            let wide = label(&mut v);
            rect(&mut v, "editor-strip");
            rect(&mut v, "toolbar-sell-caption");
            let syncs = SYNCS.get();
            for _ in 0..3 {
                v.simulate_frame();
            }
            v.update(|_, cx| cx.set_view_render_tracking(true));
            for _ in 0..3 {
                v.simulate_frame();
            }
            let idle = v.update(|_, cx| cx.take_view_render_counts());
            assert!(
                !idle
                    .iter()
                    .any(|(name, n)| name.contains("regions::Region") && *n != 0),
                "{idle:?}"
            );
            ed.update(&mut t.cx, |e, cx| e.rename("A".into(), cx));
            v.simulate_frame();
            let renamed = v.update(|_, cx| cx.take_view_render_counts());
            assert!(
                renamed
                    .iter()
                    .any(|(name, n)| name.contains("regions::Header") && *n != 0),
                "missing rename redraw: {renamed:?}"
            );
            let narrow = label(&mut v);
            assert!(narrow < wide, "header did not fit the renamed draft");
            assert_eq!(SYNCS.get(), syncs, "renaming rebuilt the panels");
            ed.update(&mut t.cx, |e, cx| {
                let mut next = e.record.draft.start().clone();
                let mut lite = LiteSectionPayload::default();
                lite.cfg.on = true;
                lite.cfg.sell_buttons = 0;
                next.insert("lite".into(), json!(lite));
                e.apply(EditOp::Replace(next), cx).unwrap();
            });
            v.simulate_frame();
            assert!(v.debug_bounds("toolbar-sell-caption").is_none());
            ed.update(&mut t.cx, Editor::undo);
            v.simulate_frame();
            rect(&mut v, "toolbar-sell-caption");
            assert_eq!(label(&mut v), narrow);
            ed.update(&mut t.cx, Editor::undo);
            v.simulate_frame();
            assert_eq!(label(&mut v), wide);
        },
    );
}

/// A drag, a selection and a typed label must not decode another section or rebuild panels.
#[test]
fn unchanged_sections_survive_selection_rename_and_divider_samples() {
    run(
        concat!(
            module_path!(),
            "::unchanged_sections_survive_selection_rename_and_divider_samples"
        ),
        |t| {
            let sections = Sections::from([
                ("lite".into(), json!(LiteSectionPayload::default())),
                ("columns".into(), json!(ColumnsSection::default())),
                ("chart_view".into(), json!(ChartViews::default())),
                ("detects".into(), json!(DetectViewCfg::default())),
            ]);
            let mut tree = copies::row(&["Orders", "ChartTabs", "Detects"]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                panic!()
            };
            children[0].0 = PresetNode::Tabs {
                panels: vec!["Orders".into(), "Assets".into()],
                active: None,
            };
            let ed = with_entries(t, PresetMode::Manual, tree, sections);
            let mut v = view(t);
            assert_eq!((DECODE.get(), SYNCS.get()), (4, 1));
            click(&mut v, "editor-block-Orders");
            t.settle();
            rect(&mut v, "editor-field-real");
            click(&mut v, "editor-name");
            v.simulate_keystrokes("ctrl-a");
            v.simulate_input("x");
            t.settle();
            assert_eq!(ed.read_with(&t.cx, |e, _| e.name.clone()), "x");
            let from = rect(&mut v, "editor-gap-0").center();
            let to = from + point(px(40.), px(0.));
            drag(&mut v, from, from + point(px(20.), px(0.)));
            v.simulate_mouse_move(to, LEFT, Modifiers::none());
            t.settle();
            rect(&mut v, "editor-readout");
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert!(ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
            click(&mut v, "editor-block-Detects");
            t.settle();
            rect(&mut v, "editor-field-size");
            click(&mut v, "editor-block-ChartTabs");
            t.settle();
            click(&mut v, "editor-field-coin");
            t.settle();
            click(&mut v, "editor-market-input");
            v.simulate_input("x");
            t.settle();
            assert_eq!(SEARCHES.get(), 1);
            for id in ["editor-block-Orders", "editor-block-ChartTabs"] {
                let at = rect(&mut v, id).center();
                v.simulate_mouse_move(at, None, Modifiers::none());
                v.simulate_frame();
            }
            assert_eq!((DECODE.get(), SYNCS.get(), SEARCHES.get()), (4, 1, 1));
            ed.update(&mut t.cx, |e, cx| {
                let mut next = e.record.draft.start().clone();
                let mut columns = ColumnsSection::default();
                columns.orders.visible.push("token".into());
                next.insert("columns".into(), json!(columns));
                e.apply(EditOp::Replace(next), cx).unwrap();
            });
            t.settle();
            assert_eq!((DECODE.get(), SYNCS.get()), (5, 2));
            ed.update(&mut t.cx, Editor::undo);
            t.settle();
            assert_eq!((DECODE.get(), SYNCS.get()), (6, 3));
        },
    );
}

/// A full-size illustration is clipped inside the flyer and never mounts a second GPU chart.
#[test]
fn new_and_existing_charts_carry_a_picture_without_mounting_a_panel() {
    run(
        concat!(
            module_path!(),
            "::new_and_existing_charts_carry_a_picture_without_mounting_a_panel"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            let from = rect(&mut v, "editor-card-ChartTabs").center();
            let to = rect(&mut v, "editor-empty").center();
            drag(&mut v, from, to);
            let landing = rect(&mut v, "editor-highlight");
            let flyer = rect(&mut v, "editor-flyer");
            assert_eq!(
                rect(&mut v, "editor-chart-picture").size,
                size(px(400.), px(230.))
            );
            assert_eq!(flyer.size.width, px(240.));
            inside(flyer, rect(&mut v, "editor-chart-caption"));
            assert_eq!(CARRIED.get(), 0);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let block = rect(&mut v, "editor-block-ChartTabs");
            assert_eq!(block, landing);
            let chart = copies::charts(PresetMode::Manual)
                .entries
                .remove("ChartTabs")
                .unwrap();
            ed.update(&mut t.cx, |e, c| {
                e.apply(
                    EditOp::SetBlock {
                        name: "ChartTabs".into(),
                        entry: Box::new(chart),
                    },
                    c,
                )
                .unwrap();
            });
            t.settle();
            let end = block.center() + point(px(30.), px(0.));
            drag(&mut v, block.center(), end);
            let flyer = rect(&mut v, "editor-flyer");
            assert_eq!(rect(&mut v, "editor-chart-picture").origin, flyer.origin);
            inside(flyer, rect(&mut v, "editor-chart-coin-XALPHAUSDT"));
            assert_eq!(CARRIED.get(), 0);
            v.simulate_mouse_up(end, LEFT, Modifiers::none());
        },
    );
}

/// A failed Add at the block limit is simulated once per gesture, even over multiple frames.
#[test]
fn a_refused_card_does_not_clone_the_record_on_every_frame() {
    run(
        concat!(
            module_path!(),
            "::a_refused_card_does_not_clone_the_record_on_every_frame"
        ),
        |t| {
            let mut tree = copies::row(&[]);
            tree.center = PresetNode::Tabs {
                panels: (0..64).map(|i| format!("Orders~{i:04}")).collect(),
                active: Some("Orders~0000".into()),
            };
            let ed = attach(t, PresetMode::Manual, tree);
            let mut v = view(t);
            let from = rect(&mut v, "editor-card-BtcMini").center();
            let to = rect(&mut v, "editor-block-Orders~0000").center();
            for gesture in 1..=2 {
                drag(&mut v, from, to);
                for offset in [2., 4., 6.] {
                    v.simulate_mouse_move(to + point(px(offset), px(0.)), LEFT, Modifiers::none());
                    v.simulate_frame();
                    rect(&mut v, "editor-no-room");
                }
                assert_eq!(CARRIED.get(), gesture);
                v.simulate_keystrokes("escape");
                v.simulate_mouse_up(to, LEFT, Modifiers::none());
                t.settle();
            }
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.can_undo()));
        },
    );
}

/// A bare instance stays bare in motion while a titled neighbour keeps its band.
#[test]
fn carried_headers_follow_each_source_slot() {
    run(
        concat!(module_path!(), "::carried_headers_follow_each_source_slot"),
        |t| {
            let mut tree = copies::row(&["Orders", "Assets"]);
            let PresetNode::Split { children, .. } = &mut tree.center else {
                panic!()
            };
            let PresetNode::Panel { bare, .. } = &mut children[0].0 else {
                panic!()
            };
            *bare = true;
            let _ed = attach(t, PresetMode::Manual, tree);
            let mut v = view(t);
            for (id, titled) in [
                ("editor-block-Orders", false),
                ("editor-block-Assets", true),
            ] {
                let from = rect(&mut v, id).center();
                let to = from + point(px(20.), px(0.));
                drag(&mut v, from, to);
                rect(&mut v, "editor-flyer");
                assert_eq!(v.debug_bounds("editor-flyer-header").is_some(), titled);
                v.simulate_mouse_up(to, LEFT, Modifiers::none());
                t.settle();
            }
        },
    );
}
