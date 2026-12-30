//! Pointer reversals, preview requirements, legacy addresses and reset dependencies.

use super::*;
use crate::config::presets::{Preset, sections::blocks::ChartTab};

/// A local test preset using only public section data.
fn preset(sections: Sections) -> Preset {
    Preset {
        id: "user.local".into(),
        mode: PresetMode::Manual,
        name: Default::default(),
        description: Default::default(),
        sections,
    }
}

/// Moving past a press already at the lower bound must undo a previous forward sample.
#[test]
fn past_press_clamps_at_minimum() {
    let start = regression::columns(&[
        ("ChartTabs", None, Some(326. / 1600.)),
        ("Orders", None, Some(1274. / 1600.)),
    ]);
    let mut d = open(PresetMode::Manual, start.clone(), &[]).unwrap();
    assert_eq!(d.slots(AREA)[1].rect[2], 320.);
    d.begin_resize(vec![], 0).unwrap();
    d.continue_resize(vec![], 0, 420., AREA).unwrap();
    d.continue_resize(vec![], 0, 300., AREA).unwrap();
    d.end_resize().unwrap();
    assert_eq!(d.slots(AREA)[1].rect[2], 320.);
    assert_eq!(d.snapshot(), start);
    assert!(!d.can_undo());
}

/// Opening a wider tab can make the old release illegal even with unchanged fractions.
#[test]
fn wider_tab_invalidates_tight_release() {
    let start = regression::columns(&[("Orders", None, Some(0.25)), ("Log", None, None)]);
    let mut d = open(PresetMode::Manual, start, &[]).unwrap();
    d.apply(
        EditOp::Resize {
            path: vec![],
            divider: 0,
            to: 230.,
        },
        AREA,
    )
    .unwrap();
    let op = EditOp::Place {
        source: Source::New(K::Chart),
        target: Target::Tab {
            strip: "Orders".into(),
            index: 1,
        },
    };
    let landed = drop_at(&mut d, op, AREA);
    assert_eq!(landed.rect[2], 320.);
    assert_eq!(d.slots(AREA)[1].rect[2], 320.);
}

/// A kept click cannot recreate an explicit block lost while the editor was closed.
#[test]
fn navigation_does_not_restore_a_removed_chart_block() {
    let p = parse_local_preset(include_str!("../../fixtures/v1/user_tabs.json")).unwrap();
    let mut start = p.sections;
    let entry = open(PresetMode::Manual, start.clone(), &[])
        .unwrap()
        .view()
        .blocks
        .entries["ChartTabs"]
        .clone();
    start.insert("blocks".into(), json!({"entries": {"ChartTabs": entry}}));
    let mut draft = open(PresetMode::Manual, start.clone(), &[]).unwrap();
    assert!(draft.show_chart("ChartTabs", "set"));
    let kept: Draft = serde_json::from_value(json!(draft)).unwrap();
    start.remove("blocks");
    for keep_legacy in [true, false] {
        if !keep_legacy {
            start.remove("chart_tabs");
        }
        let mut live = start.clone();
        kept.sections().merge_into(&mut live).unwrap();
        assert_eq!(live, start);
    }
}

/// A legacy Custom tab may be the fourth surviving address despite being the only comparison.
#[test]
fn live_numbers_survive_edit_and_copy() {
    let p = parse_local_preset(include_str!("../../fixtures/v1/user_tabs.json")).unwrap();
    let start = p.sections.clone();
    let mut d = Draft::open(
        p,
        &[],
        15,
        Drawn::new(),
        TabNumbers::from([(
            "ChartTabs".into(),
            [("set".into(), 100003), ("add".into(), 9)].into(),
        )]),
    )
    .unwrap();
    assert_eq!(d.snapshot(), start);
    assert!(d.declared_sets().contains(&100003));
    let mut navigated = d.clone();
    assert!(navigated.show_chart("ChartTabs", "set"));
    let mut saved = start.clone();
    navigated.sections().merge_into(&mut saved).unwrap();
    let chart = &saved["blocks"]["entries"]["ChartTabs"]["settings"];
    assert_eq!(chart["shown"], "set");
    assert_eq!(chart["tabs"][1]["set"], 9);
    assert_eq!(chart["tabs"][2]["set"], 100003);
    let mut entry = d.view().blocks.entries["ChartTabs"].clone();
    entry.header = Some(false);
    d.apply(
        EditOp::SetBlock {
            name: "ChartTabs".into(),
            entry: Box::new(entry),
        },
        AREA,
    )
    .unwrap();
    let tabs = &d.snapshot()["blocks"]["entries"]["ChartTabs"]["settings"]["tabs"];
    assert_eq!(tabs[1]["set"], 9);
    assert_eq!(tabs[2]["set"], 100003);
    assert!(d.undo());
    let mut resumed: Draft = serde_json::from_value(json!(d)).unwrap();
    copy_chart(&mut resumed);
    assert_eq!(resumed.sections().copy_sets, [(100003, 100007)]);
}

/// Two imported unnamed comparisons may already collide. A newly introduced collision is refused.
#[test]
fn imported_collisions_are_repaired_on_write() {
    let name = "ChartTabs~copy";
    let tab = ChartTab {
        id: "custom".into(),
        kind: TabKind::Custom,
        ..view::main_tab()
    };
    let entry = BlockEntry {
        settings: Some(BlockSettings::Chart(ChartBlock {
            tabs: vec![tab],
            shown: None,
            strip: None,
        })),
        ..Default::default()
    };
    let mut start = regression::columns(&[("ChartTabs", None, None), (name, None, Some(0.5))]);
    start.insert(
        "blocks".into(),
        json!({"entries":{"ChartTabs":entry,"ChartTabs~copy":entry}}),
    );
    let mut d = open(PresetMode::Manual, start, &[]).unwrap();
    for host in ["ChartTabs", name] {
        let mut edited = entry.clone();
        edited.header = Some(false);
        let op = EditOp::SetBlock {
            name: host.into(),
            entry: Box::new(edited),
        };
        assert!(d.preview(&op, AREA).is_ok());
        d.apply_with_sets(op, AREA, |_| Some(100011)).unwrap();
    }
    assert_eq!(chart(&d, name).tabs[0].set, Some(100011));
    assert!(d.sections().copy_sets.is_empty());
    assert_eq!(
        d.apply(
            EditOp::SetBlock {
                name: name.into(),
                entry: Box::new(entry)
            },
            AREA
        ),
        Err(Refusal::Invalid)
    );
}

/// Folding an open side must not let chart comfort resize an untouched outer row.
#[test]
fn split_below_open_side_preserves_row() {
    let start = Sections::from([(
        "manual_dock".into(),
        json!({"engine":"editor",
       "left":[{"kind":"panel","name":"Log"},0.3],
       "right":[{"kind":"panel","name":"Orders"},0.3],
       "center":{"kind":"panel","name":"ChartTabs"}}),
    )]);
    let area = Area {
        size: [1094., 606.],
        ..AREA
    };
    let mut d = Draft::open(
        preset(start),
        &[],
        13,
        Drawn::from([(vec![], vec![328., 426., 328.])]),
        TabNumbers::new(),
    )
    .unwrap();
    d.apply(
        EditOp::Place {
            source: Source::New(K::News),
            target: Target::Edge {
                path: vec![0],
                side: Side::Bottom,
            },
        },
        area,
    )
    .unwrap();
    let save = d.save(area).unwrap();
    assert_eq!(save.slots, d.slots(area));
    let mut live = d.start().clone();
    save.changes.merge_into(&mut live).unwrap();
    let reopened = open(PresetMode::Manual, live, &[]).unwrap();
    let widths: Vec<_> = reopened
        .slots(area)
        .into_iter()
        .filter(|s| s.path.len() == 1)
        .map(|s| s.rect[2])
        .collect();
    for (got, want) in widths.into_iter().zip([328., 426., 328.]) {
        assert!((got - want).abs() < 0.01);
    }
}

/// A reset invalidates followers, including copies, but must preserve a copy's own columns.
#[test]
fn reset_rebuilds_dependent_views() {
    let mut start = regression::columns(&[
        ("Orders", None, None),
        ("Orders~copy", None, None),
        ("Orders~self", None, None),
        ("Report", None, None),
        ("Detects", None, None),
        ("Log", None, None),
    ]);
    start.insert(
        "blocks".into(),
        json!({"entries":{
            "Orders":{"settings":{"kind":"table","cores":"all","filter_row":false}},
            "Orders~copy":{"settings":{"kind":"table","cores":"all","columns":{"visible":[],"order":["size"]}}},
            "Orders~self":{"settings":{
            "kind":"table", "cores":"all", "columns":{"visible":["size"],"order":[]}
        }}}}),
    );
    let mut d = open(PresetMode::Manual, start.clone(), &[]).unwrap();
    let mut reset = start;
    reset.insert(
        "columns".into(),
        json!({"orders":{"visible":["coin"],"order":[]},"report":{"visible":[],"order":[]}}),
    );
    reset.insert(
        "detects".into(),
        json!(crate::config::DetectViewCfg::default()),
    );
    d.apply(EditOp::Replace(reset), AREA).unwrap();
    assert_eq!(d.block_state("Orders"), Some(BlockState::Changed));
    assert_eq!(d.block_state("Orders~copy"), Some(BlockState::Changed));
    assert_eq!(d.block_state("Orders~self"), Some(BlockState::Unchanged));
    assert_eq!(d.block_state("Detects"), Some(BlockState::Changed));
    assert_eq!(d.block_state("Report"), Some(BlockState::Unchanged));
    assert_eq!(d.block_state("Log"), Some(BlockState::Unchanged));
    assert!(d.undo());
    assert_eq!(d.block_state("Orders"), Some(BlockState::Unchanged));
    assert_eq!(d.block_state("Orders~copy"), Some(BlockState::Unchanged));
    assert_eq!(d.block_state("Orders~self"), Some(BlockState::Unchanged));
}

/// A file at capacity is checked on release, never during a pointer sample.
/// Refusal must also undo the transient history entry.
#[test]
fn oversize_release_restores_press() {
    use crate::config::presets::{MAX_PRESET_BYTES, to_json};
    let mut p = preset(sections(row(&["Orders", "Log"])));
    p.sections.insert("future".into(), json!(""));
    let room = MAX_PRESET_BYTES - to_json(&p).len();
    p.sections.insert("future".into(), json!("x".repeat(room)));
    assert_eq!(to_json(&p).len(), MAX_PRESET_BYTES);
    let mut d = Draft::open(p, &[], 15, Drawn::new(), TabNumbers::new()).unwrap();
    d.begin_resize(vec![], 0).unwrap();
    d.continue_resize(vec![], 0, 800., AREA).unwrap();
    assert_eq!(d.end_resize(), Err(Refusal::Limit));
    assert_eq!(d.snapshot(), *d.start());
    assert!(!d.can_undo());
}
