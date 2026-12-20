//! Large trigger bundles with repeated strategy IDs across cores.

use std::rc::Rc;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px, size};
use moon_core::feed::StrategyRow;
use moon_core::feed::trigger_keys::CoreKeys;
use moon_ui::MoonPalette;

use super::{SchemeInputs, SchemeModel, build, lines_canvas};
use crate::test_support::bench::measure;

/// Six setters sharing two keys, each consumed by every listener on that core.
fn rows(count: u64) -> Vec<StrategyRow> {
    (1..=count)
        .map(|id| {
            let fields = match id {
                1..=3 => [("TriggerKey", "1"), ("TriggerKeysBL", "1")],
                4..=6 => [("TriggerKey", "2"), ("TriggerKeysBL", "2")],
                _ => [("TriggerByKey", "1=100000 2=300"), ("TriggerSeconds", "60")],
            };
            StrategyRow {
                id,
                name: format!("Strategy {id:03} with a descriptive title"),
                kind: "Signal".into(),
                kind_ordinal: 0,
                folder_path: String::new(),
                checked: true,
                last_edit_ms: 0,
                active: None,
                is_short: false,
                fields: fields
                    .into_iter()
                    .map(|(k, v)| (k.into(), v.into()))
                    .collect(),
            }
        })
        .collect()
}

/// Use the production map and scheme builders without a session or live accounts.
fn large_scheme(width: f32) -> SchemeModel {
    let rows = rows(26);
    let maps = [25, 26].map(|n| Rc::new(CoreKeys::build(&rows[..n], None)));
    let cores: Vec<_> = (1..=26)
        .map(|core| (core, maps[usize::from(core <= 11)].clone(), None))
        .collect();
    build(SchemeInputs {
        cores: &cores,
        keyless: false,
        open: None,
        width: super::layout_width(width),
        row_h: 38.0,
        core_name: &|core| format!("CORE_{core}"),
        row: &|_, id| {
            let r = rows.iter().find(|r| r.id == id)?;
            Some((r.name.clone(), r.kind.clone(), r.is_short))
        },
        fields: &|_, _| Vec::new(),
    })
}

/// A wide, single bundle must give the names and wires the available space.
#[test]
fn wide_bundle_uses_the_pane_for_names_and_links() {
    let model = large_scheme(1180.0);
    assert_eq!(model.plaques.len(), 661);
    let frame = model.layout.blocks[0].2;
    let a = model.plaques.iter().find(|p| p.id == 1).unwrap().rect;
    let b = model.plaques.iter().find(|p| p.id == 7).unwrap().rect;
    assert!(frame.w >= 1100.0, "unused width: {frame:?}");
    assert!(a.w >= 400.0 && b.w >= 400.0, "names: {a:?}, {b:?}");
    assert!(b.x - (a.x + a.w) >= 100.0, "links: {a:?}, {b:?}");
}

/// Isolate the actual path construction and GPUI paint work from the tree and editors.
struct WireBench(Rc<SchemeModel>);

impl Render for WireBench {
    /// Constrain the same tall canvas to one window of visible connections.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().overflow_hidden().child(
            div()
                .relative()
                .w_full()
                .h(px(self.0.layout.h))
                .child(lines_canvas(self.0.clone(), MoonPalette::active(cx))),
        )
    }
}

/// Measure repeated frame draws separately from rebuilding the layout.
#[gpui::test]
#[ignore = "manual trigger diagram performance measurement"]
fn bench_trigger_scheme(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    measure("trigger_scheme_build cores=26 cards=661", 15, || {
        large_scheme(1180.0)
    });
    let model = Rc::new(large_scheme(1180.0));
    println!(
        "diagram cards={} links={} frame={:?}",
        model.plaques.len(),
        model.lines.len(),
        model.layout.blocks[0].2
    );
    let handle = cx.open_window(size(px(1180.0), px(1050.0)), |_, _| WireBench(model));
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    measure("trigger_scheme_wire_paint cores=26 cards=661", 25, || {
        visual.update(|window, cx| {
            let _ = window.draw(cx);
        });
    });
}

/// Scrolling by multiple screens must mount the actual visible cards on that frame,
/// including a partially visible card, while keeping only the active popup offscreen.
#[test]
fn jumps_mount_only_the_viewport_and_the_controlled_popup() {
    let model = large_scheme(1180.0);
    let next = model.layout.lanes[14].1.y + 120.0;
    for offset in [0.0, -next, -model.layout.h * 2.0] {
        let view = super::Viewport::for_scroll(offset, 1050.0, model.layout.h);
        let visible: Vec<_> = model.visible_plaques(view, Some((26, 22))).collect();
        assert!(visible.len() < 32, "mounted {} cards", visible.len());
        let start = (-offset).clamp(0.0, model.layout.h - 1050.0);
        let mut covered = 0;
        for (i, p) in model.plaques.iter().enumerate() {
            if p.rect.y < start + 1050.0 && p.rect.y + p.rect.h > start {
                assert!(visible.contains(&i), "missing card {i} at {start}");
                covered += 1;
            }
        }
        assert!(covered >= 8);
        assert!(
            visible
                .iter()
                .any(|&i| (model.plaques[i].core, model.plaques[i].id) == (26, 22))
        );
    }
}

/// The two keys run separately, each reaching exactly the setters and listeners
/// in its own lane, even when all other cores repeat the same strategy IDs.
#[test]
fn shared_keys_keep_distinct_connections_and_never_cross_cores() {
    use super::Stroke;
    let model = large_scheme(1180.0);
    let mut through = 0;
    for (_, lane) in &model.layout.lanes {
        let in_lane = |y: f32| lane.y <= y && y < lane.y + lane.h;
        let local: Vec<_> = model.lines.iter().filter(|l| in_lane(l.from.1)).collect();
        assert!(local.iter().all(|l| in_lane(l.to.1)));
        let spines: Vec<_> = local.iter().filter(|l| l.stroke == Stroke::Spine).collect();
        assert_eq!(spines.len(), 2);
        assert_ne!(spines[0].from.0, spines[1].from.0);
        let v = super::Viewport {
            top: lane.y + 700.0,
            bottom: lane.y + 900.0,
        };
        for s in spines {
            let branches: Vec<_> = local
                .iter()
                .filter(|l| l.stroke == Stroke::Branch && l.to.0 == s.from.0)
                .collect();
            let setters = branches.iter().filter(|b| b.from.0 < b.to.0).count();
            assert_eq!(setters, 3);
            assert!(branches.len() == 22 || branches.len() == 23);
            assert!(
                branches
                    .iter()
                    .all(|b| b.to.1 >= s.from.1 && b.to.1 <= s.to.1)
            );
            if v.intersects(s.from.1, s.to.1) {
                through += 1;
            }
        }
    }
    assert_eq!(through, 52);
}

/// A disabled source and a disabled target stay muted independently, while
/// a blacklist and a sell on the same key retain their own direct strokes.
#[test]
fn joined_starts_preserve_each_ends_live_state_and_other_roles() {
    use super::{EdgeRole, Line, Stroke, wires};
    let edge = |from, to, role, live| {
        (
            wires::Channel::Between {
                block: 0,
                key: 5,
                gap: Default::default(),
            },
            Line {
                from: (100.0, from),
                to: (250.0, to),
                stroke: Stroke::Link(role),
                live,
            },
        )
    };
    let lines = wires::route(
        &[],
        [
            edge(10.0, 40.0, EdgeRole::Start, false),
            edge(10.0, 50.0, EdgeRole::Start, false),
            edge(20.0, 40.0, EdgeRole::Start, true),
            edge(20.0, 50.0, EdgeRole::Start, false),
            edge(20.0, 60.0, EdgeRole::Block, true),
            edge(20.0, 70.0, EdgeRole::Sell, false),
        ]
        .into_iter(),
    );
    let branches: Vec<_> = lines
        .iter()
        .filter(|l| l.stroke == Stroke::Branch)
        .map(|l| (l.from.1, l.live))
        .collect();
    assert_eq!(
        branches,
        [(10.0, false), (20.0, true), (40.0, true), (50.0, false)]
    );
    let spines: Vec<_> = lines
        .iter()
        .filter(|l| l.stroke == Stroke::Spine)
        .map(|l| (l.from.1, l.to.1, l.live))
        .collect();
    assert_eq!(
        spines,
        [(10.0, 20.0, false), (20.0, 40.0, true), (40.0, 50.0, false)]
    );
    for (role, live) in [(EdgeRole::Block, true), (EdgeRole::Sell, false)] {
        assert!(
            lines
                .iter()
                .any(|l| l.stroke == Stroke::Link(role) && l.live == live)
        );
    }
}

/// Restore a very wide tree into the actual minimum window, leave other tabs alone,
/// and keep enough room for a selected strategy's editor across resize buckets.
#[test]
fn a_wide_saved_tree_still_leaves_an_editable_column() {
    use crate::strategies::{
        right_tab::RightTab,
        split::{PANEL_SPLIT_W, TreeLayout},
    };
    let requested = 900.0_f32;
    let limit = |tab, width| TreeLayout::fit(tab, width, super::MIN_PANE_W).width(requested);
    assert_eq!(limit(RightTab::Params, 920.0), requested);
    assert_eq!(limit(RightTab::Triggers, 1920.0), requested);
    let rows = rows(8);
    let map = Rc::new(CoreKeys::build(&rows, None));
    for viewport in [920.0, 922.5, 1200.0, 1413.0, 1632.0, 1730.0, 2060.0] {
        let width = viewport - limit(RightTab::Triggers, viewport) - PANEL_SPLIT_W;
        let model = build(SchemeInputs {
            cores: &[(1, map.clone(), None)],
            keyless: false,
            open: Some((1, 7)),
            width: super::layout_width(width),
            row_h: 38.0,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        });
        let editor = model.plaques.iter().find(|p| p.id == 7).expect("editor");
        assert!(
            editor.rect.w >= 420.0,
            "window {viewport}, {:?}",
            editor.rect
        );
        assert!(model.layout.w + 24.0 <= width + 0.01, "window {viewport}");
        for (i, p) in model.plaques.iter().enumerate() {
            let a = p.rect;
            assert!(a.x >= 0.0 && a.x + a.w <= model.layout.w);
            for b in model.plaques.iter().skip(i + 1).map(|p| p.rect) {
                assert!(
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y,
                    "overlap at {viewport}: {a:?}, {b:?}"
                );
            }
        }
        let away = super::Viewport {
            top: 10000.0,
            bottom: 10500.0,
        };
        let mounted: Vec<_> = model
            .visible_plaques(away, None)
            .map(|i| model.plaques[i].id)
            .collect();
        assert_eq!(mounted, [7]);
    }
}

/// Going from a late core to its selected bundle and back must reveal the same
/// strategy in each coordinate system. A routine revision must leave scrolling alone.
#[test]
fn editor_is_revealed_only_on_selection_changes() {
    let full = large_scheme(1180.0);
    let selected = build(SchemeInputs {
        cores: &[(26, Rc::new(CoreKeys::build(&rows(25), None)), None)],
        keyless: true,
        open: Some((26, 23)),
        width: 1180.0,
        row_h: 38.0,
        core_name: &|_| String::new(),
        row: &|_, _| None,
        fields: &|_, _| Vec::new(),
    });
    let enter = selected.reveal_after(Some(&full)).expect("reveal editor");
    let leave = full
        .reveal_after(Some(&selected))
        .expect("restore the lane");
    assert!(enter > 1000.0 && enter < selected.layout.h);
    assert!(leave > full.layout.lanes[25].1.y);
    assert!((leave - enter - full.layout.lanes[25].1.y).abs() < 0.1);
    assert_eq!(selected.reveal_after(Some(&selected)), None);
}

/// A folder can select multiple members of one shared key, alongside keyless
/// strategies. It should expand each covered bundle once and omit the keyless rows.
#[test]
fn folder_and_explicit_selection_differ_only_on_untracked_members() {
    let mut sample = rows(8);
    sample[7].fields.clear();
    let map = CoreKeys::build(&sample, None);
    let selection = super::Narrow {
        ids: [1, 7, 8].into_iter().collect(),
        ..Default::default()
    };
    assert_eq!(
        super::drawn(&map, Some(&selection), false),
        (1..=7).collect::<Vec<_>>()
    );
    assert_eq!(
        super::drawn(&map, Some(&selection), true),
        (1..=8).collect::<Vec<_>>()
    );
}

/// Skipping over an intermediate strategy must never put a junction or a
/// shared vertical line underneath its opaque card.
#[test]
fn shared_start_cannot_run_through_an_intermediate_column() {
    let mut sample = rows(4);
    sample[0].fields = vec![("TriggerKey".into(), "1".into())];
    sample[1].fields = vec![
        ("TriggerByKey".into(), "1".into()),
        ("TriggerKey".into(), "2".into()),
    ];
    for listener in &mut sample[2..] {
        listener.fields = vec![("TriggerByKey".into(), "1 2".into())];
    }
    let model = build(SchemeInputs {
        cores: &[(1, Rc::new(CoreKeys::build(&sample, None)), None)],
        keyless: false,
        open: None,
        width: 940.0,
        row_h: 38.0,
        core_name: &|_| String::new(),
        row: &|_, _| None,
        fields: &|_, _| Vec::new(),
    });
    let middle = model
        .plaques
        .iter()
        .find(|p| p.id == 2)
        .expect("middle column")
        .rect;
    assert!(
        model
            .lines
            .iter()
            .any(|l| l.from.0 < middle.x && l.to.0 > middle.x + middle.w),
        "connections spanning the middle column must survive"
    );
    assert!(
        model
            .lines
            .iter()
            .filter(|l| l.stroke == super::Stroke::Spine)
            .all(|l| l.from.0 <= middle.x || l.from.0 >= middle.x + middle.w)
    );
}

/// Two different keys can meet the left and right banks at exactly the same
/// height. They must not draw a single continuous stroke between their junctions.
#[test]
fn opposite_branches_do_not_join_unrelated_keys() {
    let model = large_scheme(1180.0);
    let branches: Vec<_> = model
        .lines
        .iter()
        .filter(|l| l.stroke == super::Stroke::Branch && l.from.1 < model.layout.lanes[1].1.y)
        .collect();
    let mut collisions = 0;
    for left in branches.iter().filter(|l| l.from.0 < l.to.0) {
        for right in branches.iter().filter(|l| l.from.0 > l.to.0) {
            if left.from.1 == right.from.1 && left.to.0 > right.to.0 {
                collisions += 1;
                assert!(
                    (left.to.1 - right.to.1).abs() >= 6.0,
                    "joined at {left:?} / {right:?}"
                );
            }
        }
    }
    assert!(collisions > 0, "exercise aligned ports on opposite banks");
}

/// Selecting a folder below the first screen should begin at its own header and
/// clearing that selection should take us back to the same core.
#[test]
fn folder_navigation_and_width_changes_reanchor_the_visible_card() {
    let full = large_scheme(1180.0);
    let sample = Rc::new(CoreKeys::build(&rows(25), None));
    let one = |width, open| {
        build(SchemeInputs {
            cores: &[(22, sample.clone(), None)],
            keyless: false,
            open,
            width,
            row_h: 38.0,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        })
    };
    let folder = one(1180.0, None);
    let edited = one(1180.0, Some((22, 23)));
    assert_eq!(
        folder.scroll_after(Some(&edited), true, true, 1770.0, 400.0),
        Some(0.0),
        "picking the parent core must show its header even if it contains the old editor"
    );
    assert_eq!(
        folder.scroll_after(Some(&full), true, true, 25000.0, 400.0),
        Some(0.0)
    );
    assert_eq!(
        full.scroll_after(Some(&folder), true, false, 0.0, 400.0),
        Some(full.layout.lanes[21].1.y)
    );
    let grid = one(788.0, Some((22, 23)));
    let columns = one(792.0, Some((22, 23)));
    let editor_y = |model: &SchemeModel| model.plaques.iter().find(|p| p.id == 23).unwrap().rect.y;
    let top = editor_y(&grid) - 66.0;
    let moved = columns
        .scroll_after(Some(&grid), false, true, top, 400.0)
        .unwrap();
    assert!(moved > top + 400.0);
    assert_eq!(editor_y(&columns) - moved, 66.0);
    assert_eq!(
        grid.scroll_after(Some(&grid), false, true, 450.0, 400.0),
        None
    );
    // A user who scrolled back to the top must not be pulled to the editor.
    assert_eq!(
        columns.scroll_after(Some(&grid), false, true, 0.0, 400.0),
        Some(0.0)
    );
}

/// At the maximum supported zoom the OS window minimum is only 460 content
/// pixels. The tree and diagram must each use the full page in this case.
#[test]
fn minimum_window_keeps_an_editor_at_high_zoom() {
    use crate::strategies::{right_tab::RightTab, split::TreeLayout};
    for zoom in [1.5, 2.0] {
        let w = 920.0 / zoom;
        let mode = TreeLayout::fit(RightTab::Triggers, w, super::MIN_PANE_W);
        assert!(mode.paged());
        assert_eq!(mode.width(900.0), w);
        assert_eq!(mode.right_width(w, 900.0), w);
        let model = build(SchemeInputs {
            cores: &[(1, Rc::new(CoreKeys::build(&rows(8), None)), None)],
            keyless: false,
            open: Some((1, 8)),
            width: super::layout_width(w),
            row_h: 38.0,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        });
        let editor = model.plaques.iter().find(|p| p.id == 8).unwrap();
        assert!(editor.rect.w >= 400.0 && editor.rect.x + editor.rect.w + 12.0 <= w);
    }
}

/// Two start keys skipping the middle column must stay distinguishable above
/// the cards even when one setter is off.
#[test]
fn separate_keys_take_separate_routes_above_the_middle_column() {
    let mut sample = rows(5);
    sample[0].fields = vec![("TriggerKey".into(), "1".into())];
    sample[0].checked = false;
    sample[1].fields = vec![("TriggerKey".into(), "4".into())];
    sample[2].fields = vec![
        ("TriggerByKey".into(), "1 4".into()),
        ("TriggerKey".into(), "2".into()),
    ];
    sample[3].fields = vec![("TriggerByKey".into(), "1 2".into())];
    sample[4].fields = vec![("TriggerByKey".into(), "4 2".into())];
    let model = build(SchemeInputs {
        cores: &[(1, Rc::new(CoreKeys::build(&sample, None)), None)],
        keyless: false,
        open: None,
        width: 940.0,
        row_h: 38.0,
        core_name: &|_| String::new(),
        row: &|_, _| None,
        fields: &|_, _| Vec::new(),
    });
    let middle = model.plaques.iter().find(|p| p.id == 3).unwrap().rect;
    let bridges: Vec<_> = model
        .lines
        .iter()
        .filter(|l| l.from.0 < middle.x && l.to.0 > middle.x + middle.w)
        .collect();
    assert_eq!(bridges.len(), 2);
    assert_ne!(bridges[0].live, bridges[1].live);
    assert!(
        bridges
            .iter()
            .all(|l| l.from.1 == l.to.1 && l.from.1 < middle.y),
        "{bridges:?}"
    );
    assert!((bridges[0].from.1 - bridges[1].from.1).abs() >= 4.);
    assert!((bridges[0].from.0 - bridges[1].from.0).abs() >= 4.);
    assert!((bridges[0].to.0 - bridges[1].to.0).abs() >= 4.);
}

/// A folded layer needs a route down the sides of the grid and across the
/// gap between layers, including the rows above and below a wider editor.
#[test]
fn folded_starts_stay_outside_every_card() {
    use super::{EdgeRole, Stroke};
    let core = Rc::new(CoreKeys::build(&rows(26), None));
    for (width, open) in [
        (460., None),
        (472., None),
        (584., None),
        (619., None),
        (600., Some((1, 1))),
        (720., Some((1, 8))),
        (788., Some((1, 23))),
    ] {
        let model = build(SchemeInputs {
            cores: &[(1, core.clone(), None)],
            keyless: false,
            open,
            width,
            row_h: 38.,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        });
        let lines: Vec<_> = model
            .lines
            .iter()
            .filter(|l| !matches!(l.stroke, Stroke::Link(EdgeRole::Block | EdgeRole::Sell)))
            .collect();
        assert_eq!(
            lines.iter().filter(|l| l.stroke == Stroke::Bridge).count(),
            2,
            "at width {width}: {} pieces for two keys",
            lines.len()
        );
        // Six setters and twenty listeners with two keys each.
        assert_eq!(
            lines.iter().filter(|l| l.stroke == Stroke::Branch).count(),
            46
        );
        for line in lines {
            assert_ne!(line.stroke, Stroke::Link(EdgeRole::Start));
            for card in &model.plaques {
                let r = card.rect;
                assert!(
                    line.from.0.max(line.to.0) <= r.x + 0.01
                        || line.from.0.min(line.to.0) >= r.x + r.w - 0.01
                        || line.from.1.max(line.to.1) <= r.y
                        || line.from.1.min(line.to.1) >= r.y + r.h,
                    "at {width} {line:?} under {r:?}"
                );
            }
        }
    }
}

/// Ten disjoint bundles should have exactly the same gap between their two
/// keys as a single one. Their x coordinates match but their y ranges do not.
#[test]
fn unrelated_bundles_do_not_compress_each_others_wiring() {
    let mut sample = rows(40);
    for (i, bundle) in sample.chunks_mut(4).enumerate() {
        let a = i * 2 + 1;
        let b = a + 1;
        bundle[0].fields = vec![("TriggerKey".into(), a.to_string())];
        bundle[1].fields = vec![("TriggerKey".into(), b.to_string())];
        for listener in &mut bundle[2..] {
            listener.fields = vec![("TriggerByKey".into(), format!("{a} {b}"))];
        }
    }
    let spacing = |rows: &[StrategyRow]| {
        let model = build(SchemeInputs {
            cores: &[(1, Rc::new(CoreKeys::build(rows, None)), None)],
            keyless: false,
            open: None,
            width: 620.,
            row_h: 38.,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        });
        let block = model.layout.blocks[0].2;
        let x: Vec<_> = model
            .lines
            .iter()
            .filter(|l| l.stroke == super::Stroke::Spine && l.from.1 < block.y + block.h)
            .map(|l| l.from.0)
            .collect();
        assert_eq!(x.len(), 2);
        (x[1] - x[0]).abs()
    };
    let one = spacing(&sample[..4]);
    assert!(one >= 6.);
    assert_eq!(spacing(&sample), one);
}

/// A folded three-layer chain with an extra direct start must carry that
/// key past the entire middle layer in the frame's outer gutter.
#[test]
fn folded_cross_layer_start_travels_around_the_middle_card() {
    let mut sample = rows(3);
    sample[0].fields = vec![("TriggerKey".into(), "1".into())];
    sample[1].fields = vec![
        ("TriggerByKey".into(), "1".into()),
        ("TriggerKey".into(), "2".into()),
    ];
    sample[2].fields = vec![("TriggerByKey".into(), "1 2".into())];
    let model = build(SchemeInputs {
        cores: &[(1, Rc::new(CoreKeys::build(&sample, None)), None)],
        keyless: false,
        open: None,
        width: 472.,
        row_h: 38.,
        core_name: &|_| String::new(),
        row: &|_, _| None,
        fields: &|_, _| Vec::new(),
    });
    let mid = model.plaques.iter().find(|p| p.id == 2).unwrap().rect;
    assert!(model.lines.iter().any(|l| l.stroke == super::Stroke::Spine
        && l.from.0 < mid.x
        && l.from.1 < mid.y
        && l.to.1 > mid.y + mid.h));
    assert_eq!(
        model
            .lines
            .iter()
            .filter(|l| l.stroke == super::Stroke::Bridge)
            .count(),
        3
    );
}

/// A single listener can receive many independent keys. Both banks and the
/// crossing above the listener must leave space between live and muted strokes.
#[test]
fn many_keys_stay_distinct_when_the_listener_folds_below_its_setters() {
    use super::Stroke;
    for (count, width, editing) in [
        (8, 472., false),
        (10, 460., true),
        (12, 619., false),
        (8, 760., true),
    ] {
        let mut sample = rows(count + 1);
        let mut keys = Vec::new();
        for r in &mut sample[..count as usize] {
            r.fields = vec![("TriggerKey".into(), r.id.to_string())];
            r.checked = r.id % 2 == 0;
            keys.push(r.id.to_string());
        }
        let listener = count + 1;
        sample[count as usize].fields = vec![("TriggerByKey".into(), keys.join(" "))];
        let model = build(SchemeInputs {
            cores: &[(1, Rc::new(CoreKeys::build(&sample, None)), None)],
            keyless: false,
            open: editing.then_some((1, listener)),
            width,
            row_h: 38.,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        });
        let mut cross = Vec::new();
        let card = model
            .plaques
            .iter()
            .find(|p| p.id == listener)
            .unwrap()
            .rect;
        assert!(card.w >= if editing { 340. } else { 248. });
        for line in &model.lines {
            assert!(line.from.0 >= 0. && line.to.0 <= width - 24.);
            if line.stroke == Stroke::Bridge {
                cross.push(line.from.1);
            }
        }
        assert_eq!(cross.len(), count as usize);
        cross.sort_by(f32::total_cmp);
        let through = |y: f32| {
            let mut tracks: Vec<_> = model
                .lines
                .iter()
                .filter(|l| l.stroke == Stroke::Spine && l.from.1 < y && y < l.to.1)
                .collect();
            tracks.sort_by(|a, b| a.from.0.total_cmp(&b.from.0));
            assert_eq!(tracks.len(), count as usize);
            assert!(tracks.iter().any(|t| t.live) && tracks.iter().any(|t| !t.live));
            for pair in tracks.windows(2) {
                let spacing = pair[1].from.0 - pair[0].from.0;
                assert!(
                    spacing >= 3.0,
                    "{count} keys at {width}, spacing {spacing} for 2px strokes"
                );
            }
        };
        through(cross[0] - 1.);
        through(cross[cross.len() - 1] + 1.);
        assert!(cross.windows(2).all(|pair| pair[1] - pair[0] >= 3.0));
    }
}

/// A key that bypasses a folded layer must follow its own listener column
/// after stretching. Otherwise a live bypass can paint over a muted key.
#[test]
fn bypass_keeps_the_same_track_as_its_listener_after_stretching() {
    use super::Stroke;
    let mut sample = rows(9);
    for r in &mut sample[..7] {
        r.fields = vec![("TriggerKey".into(), r.id.to_string())];
    }
    sample[0].checked = false;
    sample[7].fields = vec![
        ("TriggerByKey".into(), "1 2 3 4 5 6 7".into()),
        ("TriggerKey".into(), "8".into()),
    ];
    sample[8].fields = vec![("TriggerByKey".into(), "5 8".into())];
    let core = Rc::new(CoreKeys::build(&sample, None));
    for width in [488., 460., 520., 592., 619., 740.] {
        let model = build(SchemeInputs {
            cores: &[(1, core.clone(), None)],
            keyless: false,
            open: None,
            width,
            row_h: 38.,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        });
        let mid = model.plaques.iter().find(|p| p.id == 8).unwrap().rect;
        let bypass = model
            .lines
            .iter()
            .find(|l| {
                l.stroke == Stroke::Spine
                    && l.from.0 < mid.x
                    && l.from.1 < mid.y
                    && l.to.1 > mid.y + mid.h
            })
            .expect("bypass");
        let entry = |slot| {
            model
                .lines
                .iter()
                .find(|l| {
                    l.stroke == Stroke::Branch && l.from == (mid.x, mid.y + super::port_y(slot))
                })
                .expect("listener branch")
        };
        let muted = entry(0);
        assert!(bypass.live && !muted.live);
        assert!(
            (bypass.from.0 - muted.to.0).abs() >= 3.0,
            "at {width}: {bypass:?} vs {muted:?}"
        );
        assert!((bypass.from.0 - entry(4).to.0).abs() < 0.01);
    }
}

/// Nine starts feed the middle card but only one skips it. Extra listeners
/// on that same bypass must not force three columns into stacked bands.
#[test]
fn a_single_bypass_shares_its_track_at_the_three_column_boundary() {
    use super::Stroke;
    for listeners in [1, 16] {
        let mut sample = rows(10 + listeners);
        for r in &mut sample[..9] {
            r.fields = vec![("TriggerKey".into(), r.id.to_string())];
        }
        sample[9].fields = vec![
            ("TriggerByKey".into(), "1 2 3 4 5 6 7 8 9".into()),
            ("TriggerKey".into(), "10".into()),
        ];
        for r in &mut sample[10..] {
            r.fields = vec![("TriggerByKey".into(), "1 10".into())];
        }
        let keys = Rc::new(CoreKeys::build(&sample, None));
        for width in [936., 940., 952.] {
            let model = build(SchemeInputs {
                cores: &[(1, keys.clone(), None)],
                keyless: false,
                open: None,
                width,
                row_h: 38.,
                core_name: &|_| String::new(),
                row: &|_, _| None,
                fields: &|_, _| Vec::new(),
            });
            let card = |id| model.plaques.iter().find(|p| p.id == id).unwrap().rect;
            let [first, mid, last] = [1, 10, 11].map(card);
            assert!(last.x + last.w <= width);
            if width < 940. {
                assert!(mid.y > first.y && last.y > mid.y);
            } else {
                assert!(
                    first.x + first.w < mid.x && mid.x + mid.w < last.x,
                    "{listeners} listeners at {width}: {first:?}, {mid:?}, {last:?}"
                );
                let mut bridges = model.lines.iter().filter(|l| l.stroke == Stroke::Bridge);
                let bypass = bridges
                    .next()
                    .expect("a single key crosses the middle card");
                assert!(bypass.from.0 < mid.x && bypass.to.0 > mid.x + mid.w);
                assert!(bridges.next().is_none());
            }
        }
    }
}

/// A wide diagram can feed a middle column and also bypass it with the
/// same start keys. A muted branch must stay distinct from its neighbours.
#[test]
fn parallel_starts_above_a_middle_column_leave_clear_tracks() {
    use super::Stroke;
    for (count, width, middle, middle_keys) in [
        (6, 940., 2, 2),
        (8, 940., 1, 8),
        (8, 940., 2, 8),
        (12, 1004., 2, 12),
        (12, 1180., 1, 12),
    ] {
        let mut sample = rows(count + middle + 1);
        let mut keys = Vec::new();
        for r in &mut sample[..count as usize] {
            r.fields = vec![("TriggerKey".into(), r.id.to_string())];
            r.checked = r.id % 2 == 0;
            keys.push(r.id.to_string());
        }
        let next = (count + 1).to_string();
        for r in &mut sample[count as usize..(count + middle) as usize] {
            r.fields = vec![
                ("TriggerByKey".into(), keys[..middle_keys].join(" ")),
                ("TriggerKey".into(), next.clone()),
            ];
        }
        keys.push(next);
        sample[(count + middle) as usize].fields = vec![("TriggerByKey".into(), keys.join(" "))];
        let model = build(SchemeInputs {
            cores: &[(1, Rc::new(CoreKeys::build(&sample, None)), None)],
            keyless: false,
            open: None,
            width,
            row_h: 38.,
            core_name: &|_| String::new(),
            row: &|_, _| None,
            fields: &|_, _| Vec::new(),
        });
        let mid = model
            .plaques
            .iter()
            .find(|p| p.id == count + 1)
            .unwrap()
            .rect;
        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut heights = Vec::new();
        for l in model.lines.iter().filter(|l| l.stroke == Stroke::Bridge) {
            assert!(l.from.0 < mid.x && l.to.0 > mid.x + mid.w && l.from.1 < mid.y);
            left.push(l.from.0);
            right.push(l.to.0);
            heights.push(l.from.1);
        }
        for mut tracks in [left, right, heights] {
            assert_eq!(tracks.len(), count as usize);
            tracks.sort_by(f32::total_cmp);
            assert!(
                tracks.windows(2).all(|p| p[1] - p[0] >= 3.0),
                "{count} keys at {width}: {tracks:?}"
            );
        }
        // Two middle listeners also create shared vertical runs in the
        // adjacent gaps. Those must fit between the bypasses and the cards.
        if middle == 2 {
            let mut vertical: Vec<_> = model
                .lines
                .iter()
                .filter(|l| l.stroke == Stroke::Spine)
                .map(|l| l.from.0)
                .collect();
            vertical.sort_by(f32::total_cmp);
            vertical.dedup();
            assert_eq!(vertical.len(), (2 * count + 1) as usize + middle_keys);
            assert!(
                vertical.windows(2).all(|pair| pair[1] - pair[0] >= 3.0),
                "{vertical:?}"
            );
        }
    }
}
