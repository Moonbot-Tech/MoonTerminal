//! Public gestures, replay and placement invariants across modes.

mod button_rows;

use super::super::{
    Axis, PresetMode, PresetNode as Node, PresetTopology, Sections,
    allocate::{allocate, need},
    codec,
    ids::{BlockKind as K, kind_of},
    parse_local_preset,
    sections::{
        blocks::{BlockEntry, BlockSettings, ChartBlock},
        chart_tabs::TabKind,
    },
};
use super::*;
use serde_json::json;
use std::collections::BTreeSet;

mod own;

thread_local! {
    /// Count all the projections which build a full dock frame during a pointer preview.
    pub(super) static DOCK_PREVIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Use the actual pretty-printed preset envelope for editor admission.
pub(super) fn open(
    mode: PresetMode,
    sections: Sections,
    detached: &[String],
) -> Result<Draft, EditError> {
    Draft::open(
        crate::config::presets::Preset {
            id: "user.test".into(),
            mode,
            name: Default::default(),
            description: Default::default(),
            sections,
        },
        detached,
        471,
        Drawn::new(),
        TabNumbers::new(),
    )
}

impl Draft {
    /// Reconstruct the complete snapshot for byte-exact assertions from the public save patch.
    pub(super) fn snapshot(&self) -> Sections {
        let mut out = self.start().clone();
        let delta = self.sections();
        for key in delta.removed {
            out.remove(&key);
        }
        out.extend(delta.changed);
        out
    }
}

/// Previewing never calls the set issuer. The accepted copy gets a free comparison address.
fn copy_chart(d: &mut Draft) -> Landing {
    let op = EditOp::Duplicate("ChartTabs".into());
    let preview = d.preview(&op, AREA).unwrap();
    let result = d.apply_with_sets(op, AREA, |_| Some(100_007)).unwrap();
    assert_eq!(preview, result);
    result
}

const AREA: Area = Area {
    size: [1600., 900.],
    gap: 6.,
};

/// A minimal manual layout carrying opaque settings.
fn sections(center: Node) -> Sections {
    Sections::from([
        (
            "manual_dock".into(),
            json!(PresetTopology {
                center,
                ..Default::default()
            }),
        ),
        ("future".into(), json!({"values":[1,2,null]})),
    ])
}

/// Start with an unmarked panel.
fn one(name: &str) -> Draft {
    open(PresetMode::Manual, sections(fold::panel(name, None)), &[]).unwrap()
}

/// Make a row with explicit wishes and a flexible first child.
fn row(names: &[&str]) -> Node {
    Node::Split {
        axis: Axis::Horizontal,
        fixed_px: None,
        children: names
            .iter()
            .enumerate()
            .map(|(i, p)| (fold::panel(p, None), (i > 0).then_some(0.25)))
            .collect(),
    }
}

/// A successful highlight must identify the actual saved leaf and its final bounds.
fn drop_at(d: &mut Draft, op: EditOp, area: Area) -> Landing {
    let before = d.snapshot();
    let preview = d.preview(&op, area).unwrap();
    assert_eq!(before, d.snapshot());
    let saved = d.apply(op, area).unwrap();
    assert_eq!(preview, saved);
    let view = EditView::read(d.view().mode, &d.snapshot()).unwrap();
    let slot = allocate(&view.dock.center, area.size, area.gap)
        .into_iter()
        .find(|s| match fold::at(&view.dock.center, &s.path) {
            Some(Node::Panel { name, .. }) => name == &saved.name,
            Some(Node::Tabs { panels, .. }) => {
                saved.tab.and_then(|i| panels.get(i)) == Some(&saved.name)
            }
            _ => false,
        })
        .unwrap();
    for (a, b) in saved.rect.into_iter().zip(slot.rect) {
        assert!((a - b).abs() < 0.1);
    }
    saved
}

/// A wrong edge, half instead of third, or an accidental full-height strip changes the highlight.
#[test]
fn every_kind_at_each_edge_and_window_side() {
    for &kind in K::ALL {
        for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            let d = usize::from(matches!(side, Side::Top | Side::Bottom));
            for target in [Target::Edge { path: vec![], side }, Target::Window { side }] {
                let mut draft = one("Log");
                let window = matches!(target, Target::Window { .. });
                let placed = drop_at(
                    &mut draft,
                    EditOp::Place {
                        source: Source::New(kind),
                        target,
                    },
                    AREA,
                );
                let extent = AREA.size[d];
                let length = if d == 1 && kind == K::DetectsStrip {
                    26.
                } else if kind == K::Buttons {
                    [180., 44.][d]
                } else if window {
                    extent / 3.
                } else {
                    (extent - 6.) * 0.5
                };
                let start = if matches!(side, Side::Left | Side::Top) {
                    0.
                } else {
                    extent - length
                };
                assert!(
                    (placed.rect[d] - start).abs() < 0.1
                        && (placed.rect[d + 2] - length).abs() < 0.1,
                    "{placed:?}"
                );
                assert_eq!(kind_of(&placed.name), Some(kind));
                assert_eq!(placed.name == kind.panel_name(), kind != K::Log);
                assert!(draft.view().blocks.entries.is_empty());
            }
        }
    }
}

/// A pre-removal child index points to the wrong node once its sibling vanishes.
#[test]
fn move_after_split_and_strip_collapse() {
    let mut tree = row(&["Orders", "Log"]);
    let Node::Split { children, .. } = &mut tree else {
        unreachable!()
    };
    children[1].0 = Node::Tabs {
        panels: vec!["Log".into(), "News".into()],
        active: None,
    };
    let mut draft = open(PresetMode::Manual, sections(tree), &[]).unwrap();
    let move_to = |name: &str, path: Vec<u16>| EditOp::Place {
        source: Source::Existing(name.into()),
        target: Target::Edge {
            path,
            side: Side::Bottom,
        },
    };
    let moved = drop_at(&mut draft, move_to("Orders", vec![1]), AREA);
    assert_eq!(moved.rect, [0., 453., 1600., 447.]);
    let moved = drop_at(&mut draft, move_to("Log", vec![1]), AREA);
    assert_eq!(moved.rect, [0., 679.5, 1600., 220.5]);
    assert!(
        matches!(fold::at(&draft.view().dock.center,&[0]),Some(Node::Panel{name,..}) if name=="News")
    );
}

/// A tiny window must not prevent a middle drop or a copy fallback. Reordering back clears dirty.
#[test]
fn compressed_tabs_and_reorder() {
    let area = Area {
        size: [91., 42.],
        gap: 6.,
    };
    let mut draft = one("Orders");
    let compressed = open(
        PresetMode::Manual,
        sections(row(&["ChartTabs", "Orders"])),
        &[],
    )
    .unwrap();
    let slots = compressed.slots(area);
    let scale = area.size[0] / (320. + 220. + area.gap);
    assert!((slots[1].rect[2] - 320. * scale).abs() < 0.01);
    assert!((slots[2].rect[0] - 326. * scale).abs() < 0.01);
    assert!((slots[2].rect[2] - 220. * scale).abs() < 0.01);
    let copy = drop_at(&mut draft, EditOp::Duplicate("Orders".into()), area);
    assert_eq!(copy.tab, Some(1));
    let add = drop_at(&mut draft, EditOp::Add(K::Chart), area);
    assert_eq!(add.tab, Some(2));
    let mut draft = open(PresetMode::Manual, draft.snapshot(), &[]).unwrap();
    let place = |index| EditOp::Place {
        source: Source::Existing("Orders".into()),
        target: Target::Tab {
            strip: "Orders".into(),
            index,
        },
    };
    assert_eq!(drop_at(&mut draft, place(2), area).tab, Some(2));
    assert!(draft.is_changed());
    drop_at(&mut draft, place(0), area);
    assert!(!draft.is_changed());
    let saved = draft.snapshot();
    assert_eq!(draft.apply(place(0), area), Err(Refusal::SamePlace));
    assert_eq!(draft.snapshot(), saved);
    draft.show(&copy.name);
    assert!(!draft.is_changed());
    assert!(
        matches!(&draft.view().dock.center,Node::Tabs{active,..} if active.as_ref()==Some(&copy.name))
    );
}

/// The boundary includes the gap and both minimums. A refused drop leaves redo intact.
#[test]
fn exact_fit_and_no_room() {
    let mut draft = one("ChartTabs");
    let area = Area {
        size: [580., 180.],
        gap: 6.,
    };
    let op = EditOp::Place {
        source: Source::New(K::Books),
        target: Target::Window { side: Side::Right },
    };
    let placed = drop_at(&mut draft, op.clone(), area);
    assert!((placed.rect[2] - 254.).abs() < 0.01);
    assert!(draft.undo());
    let small = Area {
        size: [579., 180.],
        ..area
    };
    assert_eq!(
        draft.apply(op, small),
        Err(Refusal::NoRoom {
            need: area.size,
            have: small.size
        })
    );
    assert!(draft.can_redo());
    assert_eq!(draft.snapshot(), *draft.start());
    assert_eq!(
        drop_at(&mut draft, EditOp::Duplicate("ChartTabs".into()), small).tab,
        Some(1)
    );
    assert!(!draft.can_redo());
}

/// The nearest donor runs out first. Only the next one should yield, and one drag undoes once.
#[test]
fn cascade_and_coalesce() {
    // Make the initial chart width explicit so its comfort cannot shift the donors.
    let mut tree = row(&["ChartTabs", "Log", "Orders", "News"]);
    let Node::Split { children, .. } = &mut tree else {
        unreachable!()
    };
    children[0].1 = Some(0.25);
    let input = sections(tree);
    let mut draft = open(PresetMode::Manual, input.clone(), &[]).unwrap();
    let area = Area {
        size: [2000., 800.],
        gap: 6.,
    };
    let resize = |to| EditOp::Resize {
        path: vec![],
        divider: 0,
        to,
    };
    draft.apply(resize(800.), area).unwrap();
    let slots = draft.slots(area);
    assert_eq!(slots[1].rect[2], 800.);
    assert_eq!(slots[2].rect[2], 220.);
    assert_eq!(slots[3].rect[2], 462.);
    assert_eq!(slots[4].rect[2], 500.);
    draft.continue_resize(vec![], 0, 4000., area).unwrap();
    assert!((draft.slots(area)[1].rect[2] - 1322.).abs() < 0.01);
    assert_eq!(draft.apply(resize(4000.), area), Err(Refusal::SmallestSize));
    assert!(draft.undo());
    assert_eq!(draft.snapshot(), input);
    assert!(!draft.can_undo());
    draft.apply(resize(10.), area).unwrap();
    assert!((draft.slots(area)[1].rect[2] - 320.).abs() < 0.01);
    draft.apply(resize(700.), area).unwrap();
    assert!(draft.undo() && draft.can_undo());
}

/// A one-line strip never grows on a divider drag.
#[test]
fn strip_is_fixed() {
    let mut draft = one("Log");
    let op = EditOp::Place {
        source: Source::New(K::DetectsStrip),
        target: Target::Window { side: Side::Top },
    };
    drop_at(&mut draft, op, AREA);
    assert_eq!(
        draft.apply(
            EditOp::Resize {
                path: vec![],
                divider: 0,
                to: 115.
            },
            AREA
        ),
        Err(Refusal::SmallestSize)
    );
}

/// Detached names must be reserved and survive both a real edit and a journal round trip.
#[test]
fn detached_slots_and_missing_reference() {
    let input = sections(row(&["ChartTabs", "Coins"]));
    let detached = ["Coins".into(), "ExchangeBooks".into()];
    let mut draft = open(PresetMode::Manual, input.clone(), &detached).unwrap();
    assert_eq!(draft.slots(AREA).len(), 1);
    assert_eq!(draft.snapshot(), input);
    let copy = draft.apply(EditOp::Add(K::Coins), AREA).unwrap();
    assert_ne!(copy.name, "Coins");
    let full = EditView::read(PresetMode::Manual, &draft.snapshot()).unwrap();
    assert_eq!(full.dock.panel_names().len(), 4);
    for p in detached {
        assert!(full.dock.panel_names().contains(&p));
    }
    let mut saved: Draft = serde_json::from_slice(&serde_json::to_vec(&draft).unwrap()).unwrap();
    assert_eq!(saved.view(), draft.view());
    assert!(saved.undo());
    assert_eq!(saved.snapshot(), input);
}

/// Access the tabs the editor presents, including a projected legacy strip.
fn chart<'a>(draft: &'a Draft, name: &str) -> &'a ChartBlock {
    let Some(BlockSettings::Chart(chart)) = &draft.view().blocks.entries[name].settings else {
        panic!("missing chart")
    };
    chart
}

/// Copied tabs get independent ids. Removing Main must keep the remaining Add and Custom choices.
#[test]
fn legacy_tabs_copy_and_main_promotion() {
    let p = parse_local_preset(include_str!("../fixtures/v1/user_tabs.json")).unwrap();
    let mut draft = open(p.mode, p.sections.clone(), &[]).unwrap();
    let original = chart(&draft, "ChartTabs").clone();
    assert_eq!(
        original.tabs.iter().map(|t| t.kind).collect::<Vec<_>>(),
        [TabKind::Main, TabKind::Add, TabKind::Custom]
    );
    let copy = copy_chart(&mut draft);
    let mut block = chart(&draft, &copy.name).clone();
    for (a, b) in block.tabs.iter().zip(&original.tabs) {
        assert_ne!(a.id, b.id);
        assert_eq!(a.view, b.view);
    }
    block.tabs.remove(0);
    let entry = BlockEntry {
        settings: Some(BlockSettings::Chart(block.clone())),
        ..Default::default()
    };
    assert_eq!(
        draft.apply(
            EditOp::SetBlock {
                name: "ExchangeBooks".into(),
                entry: Box::new(entry.clone())
            },
            AREA
        ),
        Err(Refusal::Invalid)
    );
    draft
        .apply(
            EditOp::SetBlock {
                name: copy.name.clone(),
                entry: Box::new(entry),
            },
            AREA,
        )
        .unwrap();
    draft
        .apply(EditOp::Remove("ChartTabs".into()), AREA)
        .unwrap();
    assert_eq!(chart(&draft, &copy.name).tabs[0].kind, TabKind::Main);
    assert_eq!(&chart(&draft, &copy.name).tabs[1..], block.tabs);
    assert_eq!(draft.snapshot()["chart_view"], p.sections["chart_view"]);
    assert!(draft.undo());
    assert_eq!(chart(&draft, &copy.name), &block);
    assert_eq!(chart(&draft, "ChartTabs"), &original);
}

/// A last chart may be removed. Reset is reversible and must include opaque sections.
#[test]
fn empty_and_replace() {
    let mut draft = one("ChartTabs");
    let start = draft.start().clone();
    draft
        .apply(EditOp::Remove("ChartTabs".into()), AREA)
        .unwrap();
    let empty = draft.snapshot();
    assert_eq!(empty["manual_dock"]["engine"], "editor");
    assert_eq!(empty["manual_dock"]["center"]["kind"], "empty");
    assert_eq!(empty["future"], start["future"]);
    let mut replacement = start.clone();
    replacement.insert("future".into(), json!(42));
    draft
        .apply(EditOp::Replace(replacement.clone()), AREA)
        .unwrap();
    assert_eq!(draft.snapshot(), replacement);
    assert!(draft.undo());
    assert_eq!(draft.snapshot(), empty);
    assert!(draft.undo());
    assert_eq!(draft.snapshot(), start);
}

/// Rail changes spare local entries. Editing the same block replaces its local override.
#[test]
fn auto_scope_and_rail() {
    let mut manual = one("Orders");
    assert_eq!(
        manual.apply(EditOp::RailWidth(90.), AREA),
        Err(Refusal::WrongMode)
    );
    let local = json!({"entries":{"Orders":{"header":true}}});
    let start = Sections::from([
        ("blocks".into(), local.clone()),
        ("auto_dock".into(), manual.snapshot()["manual_dock"].clone()),
    ]);
    let mut draft = open(PresetMode::Auto, start.clone(), &[]).unwrap();
    for (to, want) in [(1., 52.), (600., 560.), (340., 340.)] {
        draft.apply(EditOp::RailWidth(to), AREA).unwrap();
        assert_eq!(draft.view().dock.auto_rail_width(), want);
    }
    assert!(!draft.is_changed());
    let set = |entry| EditOp::SetBlock {
        name: "Orders".into(),
        entry: Box::new(entry),
    };
    draft
        .apply(
            set(BlockEntry {
                header: Some(false),
                ..Default::default()
            }),
            AREA,
        )
        .unwrap();
    assert!(
        draft.snapshot()["blocks"]["entries"]
            .get("Orders")
            .is_none()
    );
    assert!(draft.sections().drop_local.contains("Orders"));
    assert_eq!(
        draft.snapshot()["auto_blocks"]["entries"]["Orders"]["header"],
        false
    );
    draft.apply(set(BlockEntry::default()), AREA).unwrap();
    assert!(draft.view().blocks.entries.is_empty());
    assert!(draft.is_changed());
    while draft.undo() {}
    assert_eq!(draft.snapshot(), start);
}

/// Persisted redo records are validated even when the visible layout looks fine.
#[test]
fn bounded_history_and_strict_restart() {
    let mut draft = one("Orders");
    for i in 0..90 {
        draft
            .apply(
                EditOp::SetBlock {
                    name: "Orders".into(),
                    entry: Box::new(BlockEntry {
                        label: Some(i.to_string()),
                        ..Default::default()
                    }),
                },
                AREA,
            )
            .unwrap();
    }
    let end = draft.snapshot();
    assert!(draft.undo());
    let mut bad = json!(draft);
    *bad.pointer_mut("/redo/0/put/blocks/entries/Orders")
        .unwrap() = json!({"settings":{"kind":"chart","tabs":[]}});
    assert!(serde_json::from_value::<Draft>(bad).is_err());
    let mut restored: Draft = serde_json::from_value(json!(draft)).unwrap();
    let mut steps = 1;
    while restored.undo() {
        steps += 1;
    }
    assert_eq!(steps, 64);
    assert_eq!(restored.snapshot(), *restored.start());
    while restored.redo() {}
    assert_eq!(restored.snapshot(), end);
}

/// A full-height window edge takes space proportionally from the entire row.
#[test]
fn proportional_window_edge() {
    let mut draft = open(PresetMode::Manual, sections(row(&["Orders", "News"])), &[]).unwrap();
    let add = EditOp::Place {
        source: Source::New(K::Log),
        target: Target::Window { side: Side::Left },
    };
    let placed = drop_at(&mut draft, add, AREA);
    let slots = draft.slots(AREA);
    assert_eq!(slots.len(), 4);
    assert!((placed.rect[2] - 1600. / 3.).abs() < 0.01);
    assert!((slots[2].rect[2] / slots[3].rect[2] - 1194. / 400.).abs() < 0.001);
    let Node::Split { children, .. } = &draft.view().dock.center else {
        unreachable!()
    };
    assert_eq!(children.iter().filter(|(_, f)| f.is_none()).count(), 1);
}

mod random;
mod regression;
mod review;
mod scene;
mod windows;
