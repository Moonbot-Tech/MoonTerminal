//! Public gestures replayed against portable wishes and the lengths on screen.

use super::*;
use crate::config::presets::{
    allocate::resize_split,
    sections::blocks::{TableBlock, TableCores, TableKind},
};

/// Create a marked horizontal split, including zero placeholders for fixed columns.
pub(super) fn columns(spec: &[(&str, Option<f32>, Option<f32>)]) -> Sections {
    let children = spec
        .iter()
        .map(|&(name, fixed_px, f)| {
            (
                Node::Panel {
                    name: name.into(),
                    fixed_px,
                    bare: false,
                },
                f,
            )
        })
        .collect();
    let mut input = sections(Node::Split {
        axis: Axis::Horizontal,
        children,
        fixed_px: None,
    });
    input.get_mut("manual_dock").unwrap()["engine"] = json!("editor");
    input
}

/// An outer divider uses workspace coordinates.
fn drag(divider: usize, to: f32) -> EditOp {
    EditOp::Resize {
        path: vec![],
        divider,
        to,
    }
}

/// The divider must survive a restart after the fixed donor makes more room for shares.
#[test]
fn fixed_donor_changes_room() {
    let input = columns(&[
        ("Orders", Some(500.), Some(0.)),
        ("Log", None, Some(0.5)),
        ("Assets", None, Some(0.5)),
    ]);
    let mut root = EditView::read(PresetMode::Manual, &input)
        .unwrap()
        .dock
        .center;
    let Node::Split { children, axis, .. } = &mut root else {
        unreachable!()
    };
    let mut lengths = [500., 544., 544.];
    resize_split(children, *axis, 1600., 6., 1, 594., &mut lengths);
    assert_eq!(lengths, [368., 220., 1000.]);
    for (slot, want) in allocate(&root, AREA.size, AREA.gap)[1..]
        .iter()
        .zip(lengths)
    {
        assert!(
            (slot.rect[2] - want).abs() < 0.01,
            "{slot:?} expected {want}"
        );
    }
}

/// A fixed column's size survives entering and leaving a strip and reopening in between.
#[test]
fn fixed_tabs_keep_column() {
    let start = columns(&[
        ("ChartTabs", None, None),
        ("ExchangeBooks", Some(398.), Some(0.)),
    ]);
    let mut draft = open(PresetMode::Manual, start, &[]).unwrap();
    draft
        .apply(
            EditOp::Place {
                source: Source::New(K::News),
                target: Target::Tab {
                    strip: "ExchangeBooks".into(),
                    index: 1,
                },
            },
            AREA,
        )
        .unwrap();
    let mut next = open(PresetMode::Manual, draft.snapshot(), &[]).unwrap();
    assert_eq!(next.slots(AREA)[2].rect[2], 398.);
    next.apply(EditOp::Remove("News".into()), AREA).unwrap();
    assert_eq!(next.slots(AREA)[2].rect[2], 398.);
}

/// Squeezing cannot make a valid drag exceed the sum of fractions or resize Log.
#[test]
fn narrow_drag_keeps_rest() {
    let start = columns(&[
        ("ChartTabs", None, None),
        ("Orders", None, Some(0.4)),
        ("Log", None, Some(0.4)),
    ]);
    let mut draft = open(PresetMode::Manual, start, &[]).unwrap();
    let area = Area {
        size: [1094., 606.],
        ..AREA
    };
    let old = draft.slots(area);
    draft.apply(drag(0, 540.), area).unwrap();
    let now = draft.slots(area);
    assert!((now[1].rect[2] - 540.).abs() < 0.01);
    assert_eq!(now[3], old[3]);
    assert_eq!(
        draft.snapshot()["manual_dock"]["center"]["children"][2][1],
        json!(0.4_f32)
    );
}

/// Each sample comes from the press, including the return through an exhausted neighbour.
#[test]
fn reverse_drag_cancels() {
    let input = columns(&[
        ("ChartTabs", None, Some(0.25)),
        ("Log", None, Some(0.25)),
        ("Orders", None, Some(0.25)),
        ("News", None, Some(0.25)),
    ]);
    let area = Area {
        size: [2000., 800.],
        ..AREA
    };
    let mut draft = open(PresetMode::Manual, input.clone(), &[]).unwrap();
    draft.apply(drag(0, 1000.), area).unwrap();
    draft.continue_resize(vec![], 0, 482., area).unwrap();
    assert_eq!(draft.snapshot(), input);
    assert!(!draft.can_undo());
}

/// Even an initial stationary sample starts a separate gesture.
#[test]
fn same_press_starts_new_drag() {
    let mut draft = open(PresetMode::Manual, sections(row(&["Orders", "Log"])), &[]).unwrap();
    draft.apply(drag(0, 800.), AREA).unwrap();
    let first = draft.snapshot();
    assert_eq!(draft.apply(drag(0, 800.), AREA), Err(Refusal::SamePlace));
    draft.continue_resize(vec![], 0, 900., AREA).unwrap();
    assert!(draft.undo());
    assert_eq!(draft.snapshot(), first);
}

/// Resizing a fixed column keeps it fixed and leaves its flexible neighbour implicit.
#[test]
fn width_on_another_monitor() {
    let input = columns(&[("Coins", Some(340.), Some(0.)), ("ChartTabs", None, None)]);
    let mut draft = open(PresetMode::Manual, input, &[]).unwrap();
    draft.apply(drag(0, 440.), AREA).unwrap();
    assert_eq!(
        draft.slots(Area {
            size: [2560., 900.],
            ..AREA
        })[1]
            .rect[2],
        440.
    );
    let Node::Split { children, .. } = &draft.view().dock.center else {
        unreachable!()
    };
    assert_eq!(children[1].1, None);
}

/// A hidden column takes back only its loan when the visible columns are resized.
#[test]
fn detached_keeps_its_fraction() {
    let start = columns(&[
        ("Orders", None, Some(0.4)),
        ("Log", None, Some(0.3)),
        ("Assets", None, Some(0.3)),
    ]);
    let mut draft = open(PresetMode::Manual, start, &["Assets".into()]).unwrap();
    draft.apply(drag(0, 800.), AREA).unwrap();
    let full = EditView::read(PresetMode::Manual, &draft.snapshot()).unwrap();
    let slots = allocate(&full.dock.center, AREA.size, AREA.gap);
    assert_eq!(slots.len(), 4);
    assert!((slots[3].rect[2] - 480.).abs() < 0.01);
    assert!((draft.slots(AREA)[1].rect[2] - 800.).abs() < 0.01);
}

/// A synthetic parking slot alone cannot keep the edited badge on.
#[test]
fn unlocated_detached_is_neutral() {
    let mut draft = open(
        PresetMode::Manual,
        sections(fold::panel("Orders", None)),
        &["Coins".into()],
    )
    .unwrap();
    for header in [Some(false), None] {
        draft
            .apply(
                EditOp::SetBlock {
                    name: "Orders".into(),
                    entry: Box::new(BlockEntry {
                        header,
                        ..Default::default()
                    }),
                },
                AREA,
            )
            .unwrap();
    }
    assert!(!draft.is_changed());
}

/// A side insertion into a fully sized row must charge both gaps to the paying slot.
#[test]
fn full_row_landing() {
    let mut draft = open(
        PresetMode::Manual,
        columns(&[("Orders", None, Some(0.5)), ("Log", None, Some(0.5))]),
        &[],
    )
    .unwrap();
    let placed = drop_at(
        &mut draft,
        EditOp::Place {
            source: Source::New(K::News),
            target: Target::Window { side: Side::Left },
        },
        AREA,
    );
    assert!((placed.rect[2] - 1600. / 3.).abs() < 0.01);
}

/// A strip card may never become a tall column.
#[test]
fn strip_card_is_one_line() {
    let mut draft = one("ChartTabs");
    let placed = draft.apply(EditOp::Add(K::DetectsStrip), AREA).unwrap();
    assert_eq!(&placed.rect[2..], &[1600., 26.]);
}

/// A wider middle drop may legitimately squeeze a previously legal workspace.
#[test]
fn middle_even_below_floor() {
    let mut draft = one("Orders");
    let placed = draft
        .apply(
            EditOp::Place {
                source: Source::New(K::Chart),
                target: Target::Tab {
                    strip: "Orders".into(),
                    index: 0,
                },
            },
            Area {
                size: [230., 150.],
                ..AREA
            },
        )
        .unwrap();
    assert_eq!(placed.tab, Some(0));
}

/// A window's local table overrides the shared one for both the form and duplication.
#[test]
fn local_auto_copy_and_remove() {
    let local = BlockEntry {
        settings: Some(BlockSettings::Table(TableBlock {
            cores: TableCores::Uids(vec![7, 9]),
            real: Some(TableKind::Emu),
            filter_row: None,
            columns: None,
        })),
        ..Default::default()
    };
    let start = Sections::from([
        (
            "auto_dock".into(),
            json!({"center":{"kind":"panel","name":"Orders"}}),
        ),
        (
            "blocks".into(),
            json!({"entries":{"Orders":local},"shown":["Orders"]}),
        ),
        (
            "auto_blocks".into(),
            json!({"entries":{"Orders":{"header":true}}}),
        ),
    ]);
    let mut d = open(PresetMode::Auto, start, &[]).unwrap();
    assert_eq!(d.view().blocks.entries["Orders"], local);
    let copy = d.apply(EditOp::Duplicate("Orders".into()), AREA).unwrap();
    assert_eq!(d.view().blocks.entries[&copy.name], local);
    d.apply(EditOp::Remove("Orders".into()), AREA).unwrap();
    let snapshot = d.snapshot();
    assert!(snapshot["blocks"]["entries"].get("Orders").is_none());
    assert_eq!(snapshot["blocks"]["shown"], json!([]));
    let resumed: Draft = serde_json::from_value(json!(d)).unwrap();
    assert_eq!(resumed.view().blocks.entries[&copy.name], local);
}

/// Removing a panel also retires its local navigation token.
#[test]
fn auto_removal_frees_shown() {
    let mut d = open(
        PresetMode::Auto,
        Sections::from([
            (
                "auto_dock".into(),
                json!({"center":{"kind":"panel","name":"Orders"}}),
            ),
            ("blocks".into(), json!({"shown":["Orders"]})),
        ]),
        &[],
    )
    .unwrap();
    d.apply(EditOp::Remove("Orders".into()), AREA).unwrap();
    assert_eq!(d.snapshot()["blocks"]["shown"], json!([]));
}

/// The legacy layout style belongs to the bare book only, so a copy needs an explicit style.
#[test]
fn copied_book_inherits_bars() {
    let p = parse_local_preset(include_str!("../../fixtures/v1/arbitrage.json")).unwrap();
    let mut d = open(p.mode, p.sections, &[]).unwrap();
    let copy = d
        .apply(EditOp::Duplicate("ExchangeBooks".into()), AREA)
        .unwrap();
    assert_eq!(
        d.snapshot()["blocks"]["entries"][&copy.name]["settings"]["style"],
        "bars"
    );
}

/// Duplicating a chart cannot leave its two Custom tabs at the same profile address.
#[test]
fn copied_chart_gets_a_new_set() {
    let p = parse_local_preset(include_str!("../../fixtures/v1/user_tabs.json")).unwrap();
    let mut d = open(p.mode, p.sections, &[]).unwrap();
    let copy = copy_chart(&mut d);
    assert!(chart(&d, &copy.name).tabs[2].set.is_some_and(|n| n != 1));
}

/// Recreating a removed legacy chart must not revive the definition's Add and Custom tabs.
#[test]
fn new_chart_has_no_legacy_settings() {
    let p = parse_local_preset(include_str!("../../fixtures/v1/user_tabs.json")).unwrap();
    let mut d = open(p.mode, p.sections, &[]).unwrap();
    d.apply(EditOp::Remove("ChartTabs".into()), AREA).unwrap();
    let added = d.apply(EditOp::Add(K::Chart), AREA).unwrap();
    assert!(!d.view().blocks.entries.contains_key(&added.name));
}

/// A copy's persistent name cannot be recycled through removal or through undo.
#[test]
fn names_in_history_are_taken() {
    let mut d = one("Orders");
    let duplicate = EditOp::Duplicate("Orders".into());
    let first = d.apply(duplicate.clone(), AREA).unwrap();
    d.apply(EditOp::Remove(first.name.clone()), AREA).unwrap();
    let second = d.apply(duplicate.clone(), AREA).unwrap();
    assert_ne!(first.name, second.name);
    assert!(d.undo());
    let third = d.apply(duplicate, AREA).unwrap();
    assert_ne!(third.name, second.name);
}

/// Empty or ambiguous strips are readable from disk but must not be authored.
#[test]
fn chart_form_refuses_missing_or_two_mains() {
    let mut draft = one("ChartTabs");
    let mut extra = view::main_tab();
    extra.id = "other".into();
    for tabs in [vec![], vec![view::main_tab(), extra]] {
        let entry = BlockEntry {
            settings: Some(BlockSettings::Chart(ChartBlock {
                tabs,
                shown: None,
                strip: None,
            })),
            ..Default::default()
        };
        let mut input = draft.start().clone();
        input.insert("blocks".into(), json!({"entries":{"ChartTabs":entry}}));
        assert!(open(PresetMode::Manual, input, &[]).is_ok());
        assert_eq!(
            draft.apply(
                EditOp::SetBlock {
                    name: "ChartTabs".into(),
                    entry: Box::new(entry)
                },
                AREA
            ),
            Err(Refusal::Invalid)
        );
    }
}

/// Removing Main cannot evict any of the sixteen tabs in a full successor.
#[test]
fn full_successor_allows_remove() {
    let mut d = one("ChartTabs");
    let next = d
        .apply(EditOp::Duplicate("ChartTabs".into()), AREA)
        .unwrap();
    let tabs = (0..16)
        .map(|i| crate::config::presets::sections::blocks::ChartTab {
            id: format!("add{i}"),
            kind: TabKind::Add,
            ..view::main_tab()
        })
        .collect();
    d.apply(
        EditOp::SetBlock {
            name: next.name.clone(),
            entry: Box::new(BlockEntry {
                settings: Some(BlockSettings::Chart(ChartBlock {
                    tabs,
                    strip: None,
                    shown: None,
                })),
                ..Default::default()
            }),
        },
        AREA,
    )
    .unwrap();
    d.apply(EditOp::Remove("ChartTabs".into()), AREA).unwrap();
    assert_eq!(chart(&d, &next.name).tabs.len(), 16);
    assert!(
        chart(&d, &next.name)
            .tabs
            .iter()
            .all(|t| t.kind == TabKind::Add)
    );
}

/// Indentation alone can push a compact draft past the file reader's limit.
#[test]
fn pretty_limit() {
    let mut start = sections(fold::panel("Orders", None));
    start.insert("future".into(), json!(vec![0; 120000]));
    assert!(matches!(
        open(PresetMode::Manual, start, &[]),
        Err(EditError::Limit)
    ));
}

/// A local entry must not shadow the accepted shared edit.
#[test]
fn shared_edit_replaces_local() {
    let mut d = open(
        PresetMode::Auto,
        Sections::from([
            (
                "auto_dock".into(),
                json!({"center":{"kind":"panel","name":"Orders"}}),
            ),
            (
                "blocks".into(),
                json!({"entries":{"Orders":{"header":true}}}),
            ),
        ]),
        &[],
    )
    .unwrap();
    d.apply(
        EditOp::SetBlock {
            name: "Orders".into(),
            entry: Box::new(BlockEntry {
                header: Some(false),
                ..Default::default()
            }),
        },
        AREA,
    )
    .unwrap();
    assert!(d.snapshot()["blocks"]["entries"].get("Orders").is_none());
}

/// Removing a neighbour frees a tab strip that once held a fixed-height feed.
/// The saved tree and its visible projection must agree on every divider after a restart.
#[test]
fn removing_a_neighbour_promotes_the_remaining_tabs() {
    let mut d = one("Orders");
    d.apply(EditOp::Add(K::DetectsStrip), AREA).unwrap();
    d.apply(
        EditOp::Place {
            source: Source::New(K::News),
            target: Target::Tab {
                strip: "DetectsStrip".into(),
                index: 1,
            },
        },
        AREA,
    )
    .unwrap();
    let before = d.snapshot();
    d.apply(EditOp::Remove("Orders".into()), AREA).unwrap();
    let saved = d.snapshot();
    let reopened = EditView::read(PresetMode::Manual, &saved).unwrap();
    assert!(matches!(&reopened.dock.center, Node::Tabs { panels, .. }
        if panels == &["DetectsStrip", "News"]));
    assert_eq!(&reopened, d.view());
    assert!(d.undo());
    assert_eq!(d.snapshot(), before);
    assert!(d.redo());
    assert_eq!(d.snapshot(), saved);
}
