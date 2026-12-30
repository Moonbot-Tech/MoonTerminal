//! Window-local geometry, isolation, partial saves and bounded replay.

use super::*;
use crate::config::presets::{Preset, sections::blocks::BlocksSection};

/// Pass a real envelope to check draft ownership and exact file sizes.
fn preset(mode: PresetMode, sections: Sections) -> Preset {
    Preset {
        id: "user.example".into(),
        mode,
        name: Default::default(),
        description: Default::default(),
        sections,
    }
}

/// Changing one local choice must leave simultaneous settings in the same live section alone.
#[test]
fn patch_merges_live_changes() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let key = view::keys(mode).0;
        let start = Sections::from([
            (
                key.into(),
                json!({"engine":"editor","center":{"kind":"tabs","panels":["Orders","Log"],"active":"Orders"}}),
            ),
            (
                "blocks".into(),
                json!({"entries":{"Orders":{"header":true},"Log":{"label":"initial"}}}),
            ),
            ("future".into(), json!(1)),
            ("lite".into(), json!({"cfg":{}})),
        ]);
        let mut d = open(mode, start.clone(), &[]).unwrap();
        assert_eq!(d.section("lite"), Some(&json!({"cfg":{}})));
        assert_eq!(d.block_state("Orders"), Some(BlockState::Unchanged));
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
        assert_eq!(d.block_state("Orders"), Some(BlockState::Changed));
        let patch = d.sections();
        assert!(!patch.changed.contains_key("future") && !patch.changed.contains_key(key));
        let mut live = start.clone();
        live.insert("future".into(), json!(2));
        live.insert("blocks".into(),json!({"entries":{"Log":{"label":"concurrent"},"Orders":{"header":true}},"shown":["Log"]}));
        patch.merge_into(&mut live).unwrap();
        assert_eq!(live["future"], 2);
        assert_eq!(live["blocks"]["entries"]["Log"]["label"], "concurrent");
        assert_eq!(live["blocks"]["shown"], json!(["Log"]));
        assert_eq!(
            live[view::keys(mode).1]["entries"]["Orders"]["header"],
            false
        );
        if mode == PresetMode::Auto {
            let mut other: BlocksSection = serde_json::from_value(start["blocks"].clone()).unwrap();
            patch.clear_local(&mut other);
            assert!(!other.entries.contains_key("Orders") && other.entries.contains_key("Log"));
        }
        assert!(d.undo());
        assert!(d.sections().changed.is_empty() && d.sections().drop_local.is_empty());
    }
}

/// A marked side row keeps the live centre concession through an unrelated edit.
#[test]
fn opening_lengths_dividers_and_redock() {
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
        preset(PresetMode::Manual, start.clone()),
        &[],
        12,
        Drawn::from([(vec![], vec![328., 426., 328.])]),
        TabNumbers::new(),
    )
    .unwrap();
    assert_eq!(d.snapshot(), start);
    assert!(!d.is_changed());
    let handles = d.dividers(area);
    assert_eq!(handles.len(), 2);
    assert!(handles[0].movable());
    assert_eq!(handles[0].limits, [220., 542.]);
    assert_eq!(handles[0].rect, [328., 0., 6., 606.]);
    assert_eq!(handles[1].rect, [760., 0., 6., 606.]);
    d.apply(
        EditOp::SetBlock {
            name: "Log".into(),
            entry: Box::new(BlockEntry {
                header: Some(false),
                ..Default::default()
            }),
        },
        area,
    )
    .unwrap();
    assert_eq!(d.dividers(area), handles);
    assert_eq!(d.snapshot()["manual_dock"], start["manual_dock"]);
    d.begin_resize(vec![], 1).unwrap();
    d.continue_resize(vec![], 1, 700., area).unwrap();
    d.end_resize().unwrap();
    assert_eq!(d.dividers(area)[1].rect[0], 700.);
    assert!(d.undo());
    assert_eq!(d.dividers(area), handles);
    d.update_detached(&["Orders".into()]).unwrap();
    assert_eq!(d.dividers(area).len(), 1);
    d.update_detached(&[]).unwrap();
    assert_eq!(d.dividers(area).len(), 2);
    assert!(d.undo() && !d.is_changed());
}

/// A copy is a new entity even when all of its settings are defaults.
#[test]
fn generation_and_kept_record() {
    let mut names = BTreeSet::new();
    for seed in [11, 21] {
        let mut d = Draft::open(
            preset(PresetMode::Manual, sections(fold::panel("Orders", None))),
            &[],
            seed,
            Drawn::new(),
            TabNumbers::new(),
        )
        .unwrap();
        let copy = d.apply(EditOp::Duplicate("Orders".into()), AREA).unwrap();
        assert!(names.insert(copy.name.clone()));
        let identity = d.block_state(&copy.name);
        assert!(matches!(identity, Some(BlockState::New(_))));
        let record = DraftRecord {
            definition_hash: "hash".into(),
            import_widened: true,
            draft: d,
        };
        let mut resumed: DraftRecord = serde_json::from_value(json!(record)).unwrap();
        assert!(resumed.import_widened);
        assert!(resumed.matches(&"user.example".into(), PresetMode::Manual, "hash"));
        assert!(!resumed.matches(&"user.other".into(), PresetMode::Manual, "hash"));
        assert!(!resumed.matches(&"user.example".into(), PresetMode::Manual, "new"));
        assert!(resumed.draft.undo() && resumed.draft.redo());
        assert_eq!(resumed.draft.block_state(&copy.name), identity);
    }
}

/// An explicit or ordinal comparison set remains reserved in both history directions.
#[test]
fn set_issuer_and_save_pairs() {
    let p = parse_local_preset(include_str!("../../fixtures/v1/user_tabs.json")).unwrap();
    let mut draft = open(p.mode, p.sections, &[]).unwrap();
    let op = EditOp::Duplicate("ChartTabs".into());
    assert_eq!(
        draft.apply_with_sets(op.clone(), AREA, |_| Some(1)),
        Err(Refusal::Invalid)
    );
    let copied = copy_chart(&mut draft);
    assert_eq!(draft.sections().copy_sets, [(100000, 100007)]);
    draft.apply(EditOp::Remove(copied.name), AREA).unwrap();
    assert!(draft.sections().copy_sets.is_empty());
    assert!(draft.declared_sets().contains(&100007));
    assert!(draft.undo() && draft.undo());
    assert!(draft.declared_sets().contains(&100007));
    assert!(draft.redo());
    assert_eq!(draft.sections().copy_sets, [(100000, 100007)]);
    let mut local = draft.snapshot();
    let blocks = local.remove("blocks").unwrap();
    let dock = local.remove("manual_dock").unwrap();
    let auto = open(
        PresetMode::Auto,
        Sections::from([("blocks".into(), blocks), ("auto_dock".into(), dock)]),
        &[],
    )
    .unwrap();
    assert!(auto.declared_sets().contains(&100007));
}

/// The journal must never repeat an unrelated large section once per edit.
#[test]
fn unchanged_payload_is_absent_from_history() {
    let mut d = one("Orders");
    for i in 0..70 {
        d.apply(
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
    assert!(d.undo());
    let value = json!(d);
    for branch in ["undo", "redo"] {
        for delta in value[branch].as_array().unwrap() {
            assert!(delta["put"].get("future").is_none());
        }
    }
    let mut resumed: Draft = serde_json::from_value(value).unwrap();
    while resumed.undo() {}
    assert_eq!(resumed.snapshot(), *resumed.start());
}

/// A hidden sibling prevents a squeezed chart from charging untouched Log for its concession.
#[test]
fn hidden_sibling_keeps_flexible_chart() {
    let start = regression::columns(&[
        ("Orders", None, Some(0.2)),
        ("ChartTabs", None, None),
        ("Log", None, Some(0.2)),
        ("Assets", None, Some(0.2)),
    ]);
    let area = Area {
        size: [1920., 900.],
        ..AREA
    };
    let mut d = open(PresetMode::Manual, start, &["Assets".into()]).unwrap();
    d.apply(
        EditOp::Resize {
            path: vec![],
            divider: 0,
            to: 900.,
        },
        area,
    )
    .unwrap();
    assert_eq!(d.slots(area)[1].rect[2], 900.);
    d.update_detached(&[]).unwrap();
    let Node::Split { children, .. } = &d.view().dock.center else {
        unreachable!()
    };
    assert_eq!(children[1].1, None);
    assert_eq!(children[2].1, Some(0.2));
    assert_eq!(children[3].1, Some(0.2));
}

/// A second gesture returning a conceded chart to comfort must forget its explicit share.
#[test]
fn separate_return_restores_implicit_chart() {
    let mut d = open(
        PresetMode::Manual,
        sections(row(&["ChartTabs", "Orders"])),
        &[],
    )
    .unwrap();
    for to in [500., 1194.] {
        d.apply(
            EditOp::Resize {
                path: vec![],
                divider: 0,
                to,
            },
            AREA,
        )
        .unwrap();
        d.end_resize().unwrap();
    }
    assert_eq!(d.snapshot(), *d.start());
    assert!(!d.is_changed());
    assert!(d.undo() && d.is_changed());
}

/// A removed panel retires navigation in other AUTO windows without resetting siblings.
#[test]
fn removal_clears_other_window_navigation() {
    let mut d = open(
        PresetMode::Auto,
        Sections::from([(
            "auto_dock".into(),
            json!({"engine":"editor","center":row(&["Orders","Log"])}),
        )]),
        &[],
    )
    .unwrap();
    d.apply(EditOp::Remove("Orders".into()), AREA).unwrap();
    let mut other = BlocksSection {
        shown: vec!["Orders".into(), "Log".into()],
        ..Default::default()
    };
    d.sections().clear_local(&mut other);
    assert_eq!(other.shown, ["Log"]);
}
