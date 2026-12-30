//! Strip gestures, the inspector and the saved tab identity must agree.

use super::*;
use crate::{
    persistence::chart_persist::ChartTabSpec,
    shell::editor::pane::chart::{self, Action},
};
use moon_core::config::ChartBucket;

/// Read the saved selection without relying on the strip's own mapping.
fn saved(t: &Terminal, ed: &Entity<Editor>, name: &str) -> ChartBlock {
    let BlockSettings::Chart(block) = settings(t, ed, name) else {
        panic!()
    };
    block
}

/// The first click on an untouched Main enables detects unless its own spec already opted in.
#[test]
fn detects_toggle_starts_at_the_effective_main_setting() {
    run(
        concat!(
            module_path!(),
            "::detects_toggle_starts_at_the_effective_main_setting"
        ),
        |t| {
            let copy = "ChartTabs~copy";
            t.backend.update(&mut t.cx, |b, _| {
                let mut spec = ChartTabSpec::new(GROUP.into(), 0, ChartBucket::Shared);
                spec.host = copy.into();
                spec.main_detects = Some(true);
                b.chart_specs.insert(0, spec);
            });
            let ed = attach(t, PresetMode::Manual, copies::row(&["ChartTabs", copy]));
            let mut v = view(t);
            for (host, next) in [("ChartTabs", true), (copy, false)] {
                ed.update(&mut t.cx, |e, c| e.select(Some(host.into()), c));
                t.settle();
                switch(&mut v, "editor-field-main-detects");
                t.settle();
                assert_eq!(saved(t, &ed, host).tabs[0].main_detects, Some(next));
            }
        },
    );
}

/// A close keeps the position until the end of the strip, even for an imported mixed order.
#[test]
fn middle_chart_closes_onto_its_visible_successor() {
    run(
        concat!(
            module_path!(),
            "::middle_chart_closes_onto_its_visible_successor"
        ),
        |t| {
            let fields = Sections::from([(
                "blocks".into(),
                json!({"entries": {
                    "ChartTabs": {"settings": {"kind":"chart","tabs":[
                        {"id":"first","kind":"main","coin":"stack","core":"active"},
                        {"id":"last","kind":"custom","coin":"stack","core":"active"},
                        {"id":"middle","kind":"add","coin":"stack","core":"active"}
                    ],"shown":"first"}}
                }}),
            )]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["ChartTabs"]), fields);
            let mut v = view(t);
            click(&mut v, "editor-chart-tab-ChartTabs-1");
            t.settle();
            let before = saved(t, &ed, "ChartTabs");
            assert_eq!(before.shown.as_deref(), Some("middle"));
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.is_changed()));
            click(&mut v, "editor-chart-close-ChartTabs-1");
            t.settle();
            assert_eq!(saved(t, &ed, "ChartTabs").shown.as_deref(), Some("last"));
            click(&mut v, "editor-chart-close-ChartTabs-1");
            t.settle();
            assert_eq!(saved(t, &ed, "ChartTabs").shown.as_deref(), Some("first"));
        },
    );
}

/// Add labels use the effective address, including holes reserved by explicit assignments.
#[test]
fn add_faces_name_the_actual_chart_number_and_group() {
    run(
        concat!(
            module_path!(),
            "::add_faces_name_the_actual_chart_number_and_group"
        ),
        |t| {
            let fields = Sections::from([(
                "blocks".into(),
                json!({"entries": {
                    "ChartTabs": {"settings": {"kind":"chart","tabs":[
                        {"id":"first","kind":"main","coin":"stack","core":"active"},
                        {"id":"auto","kind":"add","coin":"stack","core":"active"},
                        {"id":"fixed","kind":"add","coin":"stack","core":"active","set":1}
                    ]}}
                }}),
            )]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["ChartTabs"]), fields);
            ed.read_with(&t.cx, |e, cx| {
                let room = Bounds::new(point(px(0.), px(0.)), size(px(720.), px(28.)));
                let controls = chart::controls(e, "ChartTabs", room, false, cx);
                let labels: Vec<_> = controls
                    .iter()
                    .filter(|c| matches!(c.action, Action::Open(_)))
                    .map(|c| c.caption())
                    .collect();
                assert_eq!(&labels[1..], ["1-UNIT_01", "2-UNIT_01"]);
            });
        },
    );
}

/// Activate Main through either the wide segmented control or the narrow list.
fn promote(t: &mut Terminal, v: &mut VisualTestContext) {
    let field = rect(v, "editor-field-tab-kind");
    let pt = point(field.left() + px(12.), field.center().y);
    v.simulate_mouse_move(pt, None, Modifiers::none());
    v.simulate_click(pt, Modifiers::none());
    t.settle();
    if v.debug_bounds("editor-tab-kind-0").is_some() {
        click(v, "editor-tab-kind-0");
        t.settle();
    }
}

/// Make the selected Add permanent without an intermediate missing or duplicate Main.
#[test]
fn main_moves_to_the_selected_chart_in_one_undo_step() {
    run(
        concat!(
            module_path!(),
            "::main_moves_to_the_selected_chart_in_one_undo_step"
        ),
        |t| {
            let fields = Sections::from([("chart_tabs".into(), json!(["main", "add"]))]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["ChartTabs"]), fields);
            let mut v = view(t);
            click(&mut v, "editor-chart-tab-ChartTabs-1");
            t.settle();
            let original = saved(t, &ed, "ChartTabs");
            promote(t, &mut v);
            let after = saved(t, &ed, "ChartTabs");
            assert_eq!(after.shown, original.shown);
            assert_eq!(after.tabs[0].id, original.tabs[1].id);
            assert_eq!(after.tabs[0].kind, TabKind::Main);
            assert_eq!(after.tabs[1].id, original.tabs[0].id);
            assert_eq!(after.tabs[1].kind, TabKind::Add);
            click(&mut v, "editor-undo");
            t.settle();
            assert_eq!(saved(t, &ed, "ChartTabs"), original);
        },
    );
}

/// A detect and its open coins address a number, so each surviving Add keeps its allocated one.
#[test]
fn untouched_adds_keep_their_numbers_across_membership_edits() {
    use crate::chart_tabs::blocks::numbered;
    use std::collections::BTreeMap;

    run(
        concat!(
            module_path!(),
            "::untouched_adds_keep_their_numbers_across_membership_edits"
        ),
        |t| {
            let fields = Sections::from([(
                "blocks".into(),
                json!({"entries": {
                    "ChartTabs": {"settings": {"kind":"chart","tabs":[
                        {"id":"primary","kind":"main","coin":"stack","core":"active"},
                        {"id":"first","kind":"add","coin":"stack","core":"active"},
                        {"id":"second","kind":"add","coin":"stack","core":"active"},
                        {"id":"third","kind":"add","coin":"stack","core":"active"}
                    ],"shown":"primary"}}
                }}),
            )]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["ChartTabs"]), fields);
            let mut v = view(t);
            let addresses = |block: &ChartBlock| {
                numbered(block)
                    .filter(|(tab, _)| tab.kind == TabKind::Add)
                    .map(|(tab, n)| (tab.id.clone(), n))
                    .collect::<BTreeMap<_, _>>()
            };
            let mut seed = 41_u32;
            for step in 0..15 {
                let before = saved(t, &ed, "ChartTabs");
                let old = addresses(&before);
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let index = if step == 0 {
                    2
                } else {
                    seed as usize % old.len()
                };
                let selected = before
                    .tabs
                    .iter()
                    .filter(|tab| tab.kind == TabKind::Add)
                    .nth(index)
                    .unwrap()
                    .id
                    .clone();
                let op = step % 3;
                ed.update(&mut t.cx, |e, cx| {
                    let action = match op {
                        0 => Action::Open(selected.clone()),
                        1 => Action::Close(selected.clone()),
                        _ => Action::New(TabKind::Add),
                    };
                    chart::edit(e, "ChartTabs", action, cx);
                });
                t.settle();
                if op == 0 {
                    promote(t, &mut v);
                }
                let after = saved(t, &ed, "ChartTabs");
                let current = addresses(&after);
                match op {
                    0 => {
                        assert_eq!(after.tabs[0].id, selected);
                        assert_eq!(after.tabs[0].kind, TabKind::Main);
                        assert_eq!(current[&before.tabs[0].id], old[&selected]);
                    }
                    1 => assert_eq!(current.len() + 1, old.len()),
                    _ => assert_eq!(current.len(), old.len() + 1),
                }
                for (id, number) in old {
                    if op == 2 || id != selected {
                        assert_eq!(current.get(&id), Some(&number), "step {step} changed {id}");
                    }
                }
                assert!(
                    numbered(&after)
                        .filter(|(tab, _)| tab.kind == TabKind::Add)
                        .map(|(_, n)| n)
                        .is_sorted()
                );
            }
        },
    );
}

/// A set is reserved by its visible owner even if the owner's block has no explicit settings.
#[test]
fn a_new_comparison_skips_a_set_owned_by_another_visible_strip() {
    run(
        concat!(
            module_path!(),
            "::a_new_comparison_skips_a_set_owned_by_another_visible_strip"
        ),
        |t| {
            let copy = "ChartTabs~copy";
            t.backend.update(&mut t.cx, |b, _| {
                for (host, num) in [("ChartTabs", 100003), (copy, 100008)] {
                    let mut spec = ChartTabSpec::new(GROUP.into(), num, ChartBucket::Shared);
                    spec.host = host.into();
                    spec.custom_coins = Some(vec![(1, "XALPHAUSDT".into())]);
                    b.chart_specs.push(spec);
                }
            });
            let ed = attach(t, PresetMode::Manual, copies::row(&["ChartTabs", copy]));
            ed.update(&mut t.cx, |e, cx| {
                chart::edit(e, copy, Action::New(TabKind::Custom), cx)
            });
            t.settle();
            let chart = saved(t, &ed, copy);
            assert_eq!(chart.tabs[1].set, Some(100008));
            let mut v = view(t);
            click(&mut v, "editor-field-set");
            t.settle();
            click(&mut v, "editor-set-0");
            t.settle();
            assert_eq!(saved(t, &ed, copy), chart);
            assert!(ed.read_with(&t.cx, |e, _| e.issue.is_none()));
        },
    );
}

/// The initial draft of a remembered built-in is clean even though the preset is edited.
#[test]
fn reopened_edited_badge_and_reset_appear_and_clear_together() {
    use moon_core::config::presets::PresetId;
    run(
        concat!(
            module_path!(),
            "::reopened_edited_badge_and_reset_appear_and_clear_together"
        ),
        |t| {
            t.choose(&PresetId::builtin("arbitrage"));
            let ed = open_current(t);
            ed.update(&mut t.cx, |e, cx| {
                e.apply(EditOp::Add(BlockKind::Figures), cx)
            })
            .unwrap();
            t.settle();
            let mut v = view(t);
            click(&mut v, "editor-done");
            for _ in 0..2 {
                t.backend
                    .update(&mut t.cx, |b, _| b.finish_pending_persistence());
                t.settle();
            }
            open_current(t);
            rect(&mut v, "editor-reset");
            rect(&mut v, "editor-chip");
            click(&mut v, "editor-reset");
            t.settle();
            assert!(v.debug_bounds("editor-reset").is_none());
            assert!(v.debug_bounds("editor-chip").is_none());
        },
    );
}
