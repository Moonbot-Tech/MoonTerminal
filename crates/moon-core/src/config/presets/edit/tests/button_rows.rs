//! Placement gestures must pass through the same admission, history and save path as a dock edit.

use crate::config::presets::{
    edit::bars::{BarOp, Source as Button},
    sections::bars::{self, BarId, BarsSection, PlaceId},
};
use serde::Deserialize;

use super::*;

const MODES: [(PresetMode, &str, &str); 2] = [
    (PresetMode::Manual, "manual_dock", "bars"),
    (PresetMode::Auto, "auto_dock", "auto_bars"),
];

/// A fixture registry different from both Full and the application's newcomer defaults.
fn visible(key: &str) -> bool {
    key == "header.clock"
}

/// Read through the serialized section a renderer would receive.
fn rows(draft: &Draft, key: &str) -> BarsSection {
    BarsSection::deserialize(draft.section(key).expect("stored rows")).unwrap()
}

/// Preview and commit use the same Lite source, even after undo and a kept-draft reload.
#[test]
fn a_row_only_step_never_rewrites_the_dock_or_loses_the_preset_fallback() {
    for (mode, dock, key) in MODES {
        let start = Sections::from([
            (
                dock.into(),
                json!({"center":{"kind":"panel","name":"Orders"}}),
            ),
            (
                "lite".into(),
                json!({"cfg":{"on":true,"size_buttons":5,"sell_buttons":2}}),
            ),
            ("future".into(), json!([11, 12])),
        ]);
        let mut d = open(mode, start.clone(), &[]).unwrap();
        d.bind_bar_defaults(None, visible);
        let place = PlaceId("trading.size_buttons".into());
        let op = EditOp::Bars(BarOp::SetCount {
            place: place.clone(),
            count: 2,
        });
        let preview = d.preview(&op, AREA).expect("preview");
        assert_eq!(d.snapshot(), start);
        assert!(!d.can_undo());
        assert_eq!(preview, d.apply(op, AREA).expect("commit"));
        assert_eq!(preview.name, place.as_str());
        let saved = d.save(AREA).unwrap().changes;
        assert_eq!(saved.changed.keys().collect::<Vec<_>>(), [key]);
        assert!(saved.removed.is_empty());
        let current = rows(&d, key);
        assert_eq!(current.find(&place).unwrap().1.count(), Some(2));
        assert!(current.find(&PlaceId("header.clock".into())).is_some());
        assert!(current.find(&PlaceId("header.ticker".into())).is_none());
        let mut kept: Draft = serde_json::from_value(json!(&d)).unwrap();
        kept.bind_bar_defaults(None, visible);
        assert!(kept.undo());
        assert_eq!(kept.snapshot(), start);
        assert!(kept.redo());
        assert_eq!(rows(&kept, key), current);
        kept.apply(EditOp::Bars(BarOp::SetCount { place, count: 5 }), AREA)
            .unwrap();
        assert_eq!(kept.snapshot(), start);
        assert!(!kept.is_changed());
    }
}

/// A refusal may consume neither a placement nor a generation and must leave redo intact.
#[test]
fn rejected_button_edit_preserves_the_exact_history_and_typed_reason() {
    let mut d = one("Orders");
    d.apply(
        EditOp::Bars(BarOp::Remove(PlaceId("header.clock".into()))),
        AREA,
    )
    .unwrap();
    assert!(d.undo());
    let original = json!(&d);
    let op = EditOp::Bars(BarOp::SetCount {
        place: PlaceId("trading.size_buttons".into()),
        count: 0,
    });
    let expected = Err(Refusal::Bars(bars::Refusal::SizeCount));
    assert_eq!(d.preview(&op, AREA), expected);
    assert_eq!(d.apply(op, AREA), expected);
    assert_eq!(json!(&d), original);
    assert!(d.redo());
    assert!(
        rows(&d, "bars")
            .find(&PlaceId("header.clock".into()))
            .is_none()
    );
}

/// A new panel and its placed control are one history step, including duplication and removal.
#[test]
fn dock_and_buttons_share_the_issued_name_in_both_history_directions() {
    for (mode, dock, key) in MODES {
        let start = Sections::from([(
            dock.into(),
            json!({"center":{"kind":"panel","name":"Orders"}}),
        )]);
        let mut d = open(mode, start.clone(), &[]).unwrap();
        let name = d.issue_button_panel();
        let clock = PlaceId("header.clock".into());
        let first = BarId::Panel(name.clone());
        let op = EditOp::Bars(BarOp::CreatePanel {
            name: name.clone(),
            source: Some(Button::Move(clock.clone())),
        });
        let preview = d.preview(&op, AREA).unwrap();
        assert_eq!(preview.name, name);
        assert_eq!(d.issue_button_panel(), name);
        assert_eq!(d.apply(op, AREA).unwrap(), preview);
        assert!(d.view().panel_names().contains(&name));
        assert_eq!(rows(&d, key).find(&clock).unwrap().0, &first);
        let issued = d.issue_button_panel();
        assert_ne!(name, issued);
        let duplicate = EditOp::Bars(BarOp::DuplicatePanel {
            source: name.clone(),
            name: issued.clone(),
        });
        d.apply(duplicate, AREA).unwrap();
        let second = BarId::Panel(issued.clone());
        let both = rows(&d, key);
        let copy = both.row(&second).unwrap().first().unwrap();
        assert_eq!(copy.key(), "header.clock");
        assert_ne!(copy.place(), &clock);
        assert!(d.view().panel_names().contains(&issued));
        d.apply(EditOp::Bars(BarOp::RemovePanel(name.clone())), AREA)
            .unwrap();
        assert!(!d.view().panel_names().contains(&name));
        assert!(rows(&d, key).row(&first).is_none());
        assert!(d.undo());
        assert_eq!(rows(&d, key), both);
        assert!(d.undo() && d.undo());
        assert_eq!(d.snapshot(), start);
        assert_ne!(d.issue_button_panel(), name, "redo still reserves the name");
        assert!(d.redo() && d.redo());
        assert_eq!(rows(&d, key), both);
    }
}

/// Stale previews cannot claim a different name from the one already shown to the user.
#[test]
fn another_panels_reserved_name_is_refused_before_any_row_moves() {
    let mut d = one("Orders");
    let original = json!(&d);
    let stale = EditOp::Bars(BarOp::CreatePanel {
        name: "Buttons~stale".into(),
        source: Some(Button::Move(PlaceId("header.clock".into()))),
    });
    assert!(d.apply(stale, AREA).is_err());
    assert_eq!(json!(&d), original);
}

/// A dock-only or label-only capture must not advertise an older reader that drops the panel.
#[test]
fn button_panel_requires_a_row_aware_reader_even_when_empty() {
    use crate::config::presets::format_of;
    for (mode, dock, _) in MODES {
        let entries = if mode == PresetMode::Manual {
            "blocks"
        } else {
            "auto_blocks"
        };
        for name in ["Buttons", "Buttons~copy"] {
            let legacy = json!({"center":{"kind":"panel", "name":name}});
            assert_eq!(format_of(&Sections::from([(dock.into(), legacy)])), 1);
            let only_dock = json!({"engine":"editor", "center":{"kind":"panel", "name":name}});
            let only_label = json!({"entries":{(name):{"label":"Desk"}}});
            for (key, value) in [(dock, only_dock), (entries, only_label)] {
                let part = Sections::from([(key.into(), value)]);
                assert_eq!(format_of(&part), 4, "{part:?}");
            }
        }
    }
}

/// Generic card and duplicate gestures must keep both copies independently editable in one step.
#[test]
fn button_panel_card_and_duplicate_keep_labels_counts_and_history_together() {
    for (mode, dock, key) in MODES {
        let start = Sections::from([(
            dock.into(),
            json!({"center":{"kind":"panel","name":"Orders"}}),
        )]);
        let mut d = open(mode, start.clone(), &[]).unwrap();
        let kind = kind_of("Buttons").expect("palette kind");
        let add = EditOp::Add(kind);
        let preview = d.preview(&add, AREA).unwrap();
        assert_eq!(preview, d.apply(add, AREA).unwrap());
        assert_eq!(preview.rect, [0., 856., 1600., 44.]);
        let first = BarId::Panel(preview.name.clone());
        assert_eq!(rows(&d, key).row(&first), Some([].as_slice()));
        assert!(d.undo());
        assert_eq!(d.snapshot(), start);
        assert!(d.redo());
        let sell = PlaceId("trading.sell_buttons".into());
        d.apply(
            EditOp::Bars(BarOp::Place {
                source: Button::Move(sell.clone()),
                row: first.clone(),
                index: 0,
            }),
            AREA,
        )
        .unwrap();
        d.apply(
            EditOp::SetBlock {
                name: preview.name.clone(),
                entry: Box::new(BlockEntry {
                    label: Some("Desk".into()),
                    ..Default::default()
                }),
            },
            AREA,
        )
        .unwrap();
        let before = d.snapshot();
        let copy_name = d.issue_button_panel();
        let gesture = EditOp::Place {
            source: Source::Copy(preview.name.clone()),
            target: Target::Tab {
                strip: preview.name.clone(),
                index: 1,
            },
        };
        assert_eq!(d.preview(&gesture, AREA).unwrap().name, copy_name);
        assert_eq!(d.apply(gesture, AREA).unwrap().tab, Some(1));
        assert_eq!(
            d.view().blocks.entries[&copy_name].label.as_deref(),
            Some("Desk")
        );
        let copy = BarId::Panel(copy_name.clone());
        let both = rows(&d, key);
        let place = both.row(&copy).unwrap()[0].place().clone();
        assert_ne!(place, sell);
        assert!(d.undo());
        assert_eq!(d.snapshot(), before);
        assert!(d.redo());
        assert!(d.show(&preview.name));
        assert!(d.show(&copy_name));
        d.apply(EditOp::Bars(BarOp::SetCount { place, count: 2 }), AREA)
            .unwrap();
        let edited = rows(&d, key);
        assert_eq!(edited.row(&copy).unwrap()[0].count(), Some(2));
        assert_eq!(edited.row(&first), both.row(&first));
        let third = d.apply(EditOp::Duplicate(copy_name), AREA).unwrap();
        assert_eq!(
            rows(&d, key).row(&BarId::Panel(third.name)).unwrap()[0].count(),
            Some(2)
        );
    }
}

/// A block label is also legal for the existing button-to-panel gesture and survives its copy.
#[test]
fn button_panel_label_is_a_setting_of_each_instance() {
    let mut d = one("Orders");
    let name = d.issue_button_panel();
    d.apply(
        EditOp::Bars(BarOp::CreatePanel {
            name: name.clone(),
            source: None,
        }),
        AREA,
    )
    .unwrap();
    d.apply(
        EditOp::SetBlock {
            name: name.clone(),
            entry: Box::new(BlockEntry {
                label: Some("Desk".into()),
                ..Default::default()
            }),
        },
        AREA,
    )
    .expect("a button panel may have a caption");
    let other = d.issue_button_panel();
    d.apply(
        EditOp::Bars(BarOp::DuplicatePanel {
            source: name.clone(),
            name: other.clone(),
        }),
        AREA,
    )
    .unwrap();
    d.apply(
        EditOp::SetBlock {
            name: name.clone(),
            entry: Box::new(BlockEntry::default()),
        },
        AREA,
    )
    .unwrap();
    assert_eq!(
        d.view().blocks.entries[&other].label.as_deref(),
        Some("Desk")
    );
    assert!(!d.view().blocks.entries.contains_key(&name));
}

/// A kept draft can undo a whole typed label, including its first creation, in one step.
#[test]
fn button_panel_typing_is_one_step_per_field_visit() {
    let mut d = one("Orders");
    let panel = d.apply(EditOp::Add(K::Buttons), AREA).unwrap().name;
    let copy = d
        .apply(EditOp::Duplicate(panel.clone()), AREA)
        .unwrap()
        .name;
    let start = d.snapshot();
    let rename = |draft: &mut Draft, name: &str, label: &str| {
        draft
            .apply(
                EditOp::SetBlock {
                    name: name.into(),
                    entry: Box::new(BlockEntry {
                        label: (!label.is_empty()).then(|| label.into()),
                        ..Default::default()
                    }),
                },
                AREA,
            )
            .unwrap();
    };
    for label in ["D", "De", "Des", "Desk"] {
        rename(&mut d, &panel, label);
    }
    let desk = d.snapshot();
    let mut kept: Draft = serde_json::from_value(json!(&d)).unwrap();
    assert!(kept.undo());
    assert_eq!(kept.snapshot(), start);
    assert!(kept.redo());
    assert_eq!(kept.snapshot(), desk);
    d.finish_rename();
    rename(&mut d, &panel, "Des");
    rename(&mut d, &panel, "D");
    let second = d.snapshot();
    rename(&mut d, &copy, "A");
    rename(&mut d, &copy, "AB");
    assert!(d.undo());
    assert_eq!(d.snapshot(), second);
    assert!(d.undo());
    assert_eq!(d.snapshot(), desk);
    // Typing back to the original leaves no phantom step or lost older history.
    rename(&mut d, &panel, "Des");
    rename(&mut d, &panel, "Desk");
    assert!(d.undo());
    assert_eq!(d.snapshot(), start);
    assert!(d.undo());
    assert!(!d.view().panel_names().contains(&copy));
}

/// Removing the neighbouring button panel frees a tab strip that once held a fixed-height feed.
/// The saved tree and its visible projection must agree on every divider after a restart.
#[test]
fn removing_button_panel_promotes_the_remaining_tabs() {
    let mut d = one("Buttons");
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
    d.apply(EditOp::Remove("Buttons".into()), AREA).unwrap();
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

/// The panel starts compact and remains resizable all the way to its own edge minima.
#[test]
fn button_panel_wish_does_not_lock_the_divider() {
    let kind = kind_of("Buttons").expect("button panel");
    for (side, axis, wish, floor) in [(Side::Right, 0, 180., 110.), (Side::Bottom, 1, 44., 34.)] {
        let mut d = one("Orders");
        let op = EditOp::Place {
            source: Source::New(kind),
            target: Target::Window { side },
        };
        let placed = drop_at(&mut d, op, AREA);
        assert_eq!(placed.rect[axis + 2], wish);
        d.apply(
            EditOp::Resize {
                path: vec![],
                divider: 0,
                to: AREA.size[axis],
            },
            AREA,
        )
        .unwrap();
        d.end_resize().unwrap();
        let saved = d.snapshot();
        let again = open(PresetMode::Manual, saved, &[]).unwrap();
        assert_eq!(again.slots(AREA).last().unwrap().rect[axis + 2], floor);
    }
}

/// A press moving along a row must not project the dock and all its sections on each pixel.
#[test]
fn row_previews_skip_the_dock_but_panel_drops_need_its_geometry() {
    let mut draft = one("Orders");
    let before = draft.snapshot();
    let clock = PlaceId("header.clock".into());
    let control = EditOp::Bars(BarOp::Place {
        source: Button::Move(clock.clone()),
        row: BarId::Trading,
        index: 0,
    });
    DOCK_PREVIEWS.set(0);
    bars::PANEL_READS.set(0);
    for _ in 0..10 {
        assert_eq!(draft.preview(&control, AREA).unwrap().name, clock.as_str());
    }
    assert_eq!(DOCK_PREVIEWS.get(), 0);
    assert_eq!(bars::PANEL_READS.get(), 0);
    assert_eq!(draft.snapshot(), before);
    let add = EditOp::PlaceButton {
        source: Button::Move(clock),
        target: Target::Window { side: Side::Bottom },
    };
    draft.preview(&add, AREA).unwrap();
    assert_eq!(DOCK_PREVIEWS.get(), 1);
    assert_eq!(draft.snapshot(), before);
    assert!(!draft.can_undo());
    let preview = draft.preview(&control, AREA).unwrap();
    assert_eq!(draft.apply(control, AREA).unwrap(), preview);
}

/// Both atomicity and the chosen side matter. The automatic panel position cannot stand in
/// for a user's left edge, and a refusal must not leave an empty panel in the journal.
#[test]
fn dropping_one_button_creates_the_pointed_panel_in_one_step() {
    for target in [
        Target::Edge {
            path: vec![],
            side: Side::Left,
        },
        Target::Window { side: Side::Bottom },
        Target::Tab {
            strip: "Orders".into(),
            index: 1,
        },
    ] {
        let mut draft = one("Orders");
        let before = draft.snapshot();
        let drop = |key: &str| EditOp::PlaceButton {
            source: Button::Move(PlaceId(key.into())),
            target: target.clone(),
        };
        let denied = Refusal::Bars(bars::Refusal::HeaderOrTradingOnly);
        assert_eq!(draft.preview(&drop("trading.stop_loss"), AREA), Err(denied));
        assert_eq!(draft.apply(drop("trading.stop_loss"), AREA), Err(denied));
        assert!(!draft.can_undo());
        assert_eq!(before, draft.snapshot());
        let land = drop_at(&mut draft, drop("header.clock"), AREA);
        match target {
            Target::Edge { .. } => assert_eq!((land.rect[0], land.rect[2]), (0., 180.)),
            Target::Window { .. } => assert_eq!(land.rect[1] + land.rect[3], AREA.size[1]),
            Target::Tab { .. } => assert_eq!(land.tab, Some(1)),
            Target::Only => unreachable!(),
        }
        let row = BarId::Panel(land.name);
        let placed = rows(&draft, "bars");
        let items = placed.row(&row).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].place().as_str(), "header.clock");
        assert_eq!(placed.find(items[0].place()).unwrap().0, &row);
        let after = draft.snapshot();
        assert!(draft.undo() && !draft.can_undo());
        assert_eq!(draft.snapshot(), before);
        assert!(draft.redo());
        assert_eq!(draft.snapshot(), after);
    }
}

/// Exercise actual moves between tab, edge, panel and row, with both a redo and a
/// branch cut after an undo. A kept draft must replay every intermediate state.
#[test]
fn seeded_mixed_button_and_block_moves_restore_each_exact_checkpoint() {
    for (mode, dock, key) in MODES {
        let start = Sections::from([
            (
                dock.into(),
                json!({"center":{"kind":"panel","name":"Orders"}}),
            ),
            (key.into(), json!(bars::derive(&|_| true, 4, 3))),
        ]);
        let mut d = open(mode, start.clone(), &[]).unwrap();
        let mut history = vec![start];
        let first = drop_at(
            &mut d,
            EditOp::PlaceButton {
                source: Button::Move(PlaceId("header.clock".into())),
                target: Target::Tab {
                    strip: "Orders".into(),
                    index: 1,
                },
            },
            AREA,
        );
        assert_eq!(first.tab, Some(1));
        history.push(d.snapshot());
        let mut seed = 1931_u32;
        let mut pick = |limit: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % limit
        };
        let mut seen = BTreeSet::new();
        let names = [
            "header.clock",
            "trading.live",
            "trading.sell_buttons",
            "chart.candles",
            "header.ticker",
        ];
        for i in 0..48 {
            if i % 7 == 5 {
                assert!(d.undo());
                let last = history.pop().unwrap();
                assert_eq!(d.snapshot(), *history.last().unwrap());
                if i % 2 == 0 {
                    assert!(d.redo());
                    assert_eq!(d.snapshot(), last);
                    history.push(last);
                }
            }
            if pick(3) == 0 {
                let target = if matches!(d.view().dock.center, Node::Tabs { .. }) {
                    seen.insert("edge");
                    Target::Window {
                        side: [Side::Left, Side::Right, Side::Top, Side::Bottom][pick(4)],
                    }
                } else {
                    seen.insert("tab");
                    Target::Tab {
                        strip: "Orders".into(),
                        index: pick(2),
                    }
                };
                drop_at(
                    &mut d,
                    EditOp::Place {
                        source: Source::Existing(first.name.clone()),
                        target,
                    },
                    AREA,
                );
            } else {
                let place = PlaceId(names[pick(names.len())].into());
                let before = rows(&d, key);
                let current = before.find(&place).unwrap().0;
                let choices: Vec<_> = [
                    BarId::Header,
                    BarId::Trading,
                    BarId::Chart,
                    BarId::Panel(first.name.clone()),
                ]
                .into_iter()
                .filter(|row| row != current)
                .collect();
                let row = choices[pick(choices.len())].clone();
                seen.insert(if matches!(row, BarId::Panel(_)) {
                    "member"
                } else {
                    "row"
                });
                let n = before.row(&row).unwrap().len();
                let index = if row == BarId::Header {
                    3 + pick(n - 3)
                } else {
                    pick(n + 1)
                };
                let op = EditOp::Bars(BarOp::Place {
                    source: Button::Move(place.clone()),
                    row: row.clone(),
                    index,
                });
                let preview = d.preview(&op, AREA).unwrap();
                assert_eq!(d.snapshot(), *history.last().unwrap());
                assert_eq!(d.apply(op, AREA).unwrap(), preview);
                assert_eq!(rows(&d, key).row(&row).unwrap()[index].place(), &place);
            }
            assert!(!d.can_redo());
            history.push(d.snapshot());
        }
        assert_eq!(seen, BTreeSet::from(["edge", "tab", "member", "row"]));
        let mut kept: Draft = serde_json::from_value(json!(&d)).unwrap();
        for checkpoint in history.iter().rev().skip(1) {
            assert!(kept.undo());
            assert_eq!(kept.snapshot(), *checkpoint);
        }
        assert!(!kept.can_undo());
        for checkpoint in history.iter().skip(1) {
            assert!(kept.redo());
            assert_eq!(kept.snapshot(), *checkpoint);
        }
        assert!(!kept.can_redo());
    }
}

/// A panel can be absent from the editable dock while its slot is reserved for a detached view.
/// A change to another strip must leave its membership and order exactly as stored.
#[test]
fn a_row_edit_preserves_a_detached_panels_reserved_placements() {
    let mut draft = one("Orders");
    let name = draft.issue_button_panel();
    let panel = BarId::Panel(name.clone());
    let clock = PlaceId("header.clock".into());
    draft
        .apply(
            EditOp::Bars(BarOp::CreatePanel {
                name: name.clone(),
                source: Some(Button::Move(clock.clone())),
            }),
            AREA,
        )
        .unwrap();
    draft.update_detached(std::slice::from_ref(&name)).unwrap();
    assert!(!draft.view().panel_names().contains(&name));
    let before = rows(&draft, "bars");
    let op = EditOp::Bars(BarOp::SetCount {
        place: PlaceId("trading.size_buttons".into()),
        count: 2,
    });
    let preview = draft.preview(&op, AREA).unwrap();
    assert_eq!(draft.apply(op, AREA).unwrap(), preview);
    let after = rows(&draft, "bars");
    assert_eq!(after.row(&panel), before.row(&panel));
    assert_eq!(after.find(&clock).unwrap().0, &panel);
    assert!(draft.undo());
    draft.update_detached(&[]).unwrap();
    assert!(draft.view().panel_names().contains(&name));
    assert_eq!(rows(&draft, "bars"), before);
}

/// A resumed draft must restore the exact last sell placement, even after unrelated edits.
#[test]
fn the_shelf_recovers_counts_from_the_active_history_branch() {
    for (mode, dock, key) in MODES {
        for inherited in [false, true] {
            let mut start = Sections::from([
                (
                    dock.into(),
                    json!({"center":{"kind":"panel","name":"Orders"}}),
                ),
                ("lite".into(), json!({"cfg":{"on":true,"sell_buttons":2}})),
            ]);
            if !inherited {
                start.insert(key.into(), json!(bars::derive(&|_| true, 4, 3)));
            }
            let mut d = open(mode, start, &[]).unwrap();
            d.bind_bar_defaults(None, visible);
            let id = PlaceId("trading.sell_buttons".into());
            d.apply(EditOp::Bars(BarOp::Remove(id.clone())), AREA)
                .unwrap();
            d.apply(
                EditOp::Bars(BarOp::SetCount {
                    place: PlaceId("trading.size_buttons".into()),
                    count: 1,
                }),
                AREA,
            )
            .unwrap();
            let mut restored: Draft = serde_json::from_value(json!(&d)).unwrap();
            restored.bind_bar_defaults(None, visible);
            let place = |d: &Draft| {
                EditOp::Bars(BarOp::Place {
                    source: d.shelf_source(bars::controls::SELLS),
                    row: BarId::Header,
                    index: 3,
                })
            };
            restored.apply(place(&restored), AREA).unwrap();
            assert_eq!(
                rows(&restored, key).find(&id).unwrap().1.count(),
                Some(if inherited { 2 } else { 3 })
            );
            for _ in 0..3 {
                assert!(restored.undo());
            }
            restored
                .apply(
                    EditOp::Bars(BarOp::SetCount {
                        place: id.clone(),
                        count: 4,
                    }),
                    AREA,
                )
                .unwrap();
            restored
                .apply(EditOp::Bars(BarOp::Remove(id.clone())), AREA)
                .unwrap();
            restored.apply(place(&restored), AREA).unwrap();
            assert_eq!(rows(&restored, key).find(&id).unwrap().1.count(), Some(4));
        }
    }
}
