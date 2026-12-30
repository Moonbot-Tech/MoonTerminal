//! Atomic moves, copies, counts and undo over real ordered button lists.

use super::*;
use crate::config::presets::sections::bars::{
    EffectiveRows, RowState, bounds,
    controls::{CORE, MODE, PRESET, SIZES, STOP, TRADE_MODE},
    derive, hotkey_silenced,
};

mod panels;
mod selection;

/// These gestures have already materialized the layout, so host state applies to it.
fn stored(section: &BarsSection) -> EffectiveRows {
    EffectiveRows {
        rows: section.clone(),
        stored: true,
    }
}

/// These steps edit a workspace with every host in view.
fn shown(_: &BarId) -> RowState {
    RowState::Shown
}

/// Look up a placement by the stable key as the editor would on initial selection.
fn id(section: &BarsSection, key: &str) -> PlaceId {
    section
        .items()
        .find(|(_, i)| i.key() == key)
        .expect("fixture control")
        .1
        .place()
        .clone()
}

/// Target indices describe the final row, after taking the source out.
fn place(source: Source, row: BarId, index: usize) -> BarOp {
    BarOp::Place { source, row, index }
}

/// A refused drag must never remove its source, even when the target is missing or locked.
#[test]
fn refused_steps_leave_the_original_untouched() {
    let mut bars = derive(&|_| true, 6, 6);
    let initial = bars.clone();
    let size = id(&bars, SIZES);
    let sell = id(&bars, SELLS);
    let clock = id(&bars, "header.clock");
    for key in [MODE, PRESET, CORE, TRADE_MODE, STOP, SIZES] {
        let selected = id(&bars, key);
        assert_eq!(
            apply(&mut bars, &BarOp::Remove(selected.clone()), 1),
            Err(Refusal::AlwaysVisible)
        );
        assert_eq!(
            apply(
                &mut bars,
                &BarOp::CreatePanel {
                    name: "Buttons".into(),
                    source: Some(Source::Move(selected))
                },
                1
            ),
            Err(Refusal::HeaderOrTradingOnly)
        );
        assert_eq!(bars, initial);
    }
    for (op, why) in [
        (
            place(Source::Move(id(&bars, MODE)), BarId::Trading, 0),
            Refusal::Pinned,
        ),
        (
            place(Source::Move(id(&bars, PRESET)), BarId::Header, 4),
            Refusal::Pinned,
        ),
        (
            place(Source::Move(clock.clone()), BarId::Header, 1),
            Refusal::ModeAndPresetFirst,
        ),
        (
            place(Source::Duplicate(clock.clone()), BarId::Header, 2),
            Refusal::ModeAndPresetFirst,
        ),
        (
            place(
                Source::Move(clock.clone()),
                BarId::Header,
                bars.row(&BarId::Header).unwrap().len() - 1,
            ),
            Refusal::WindowButtonsLast,
        ),
        (
            place(Source::Move(clock.clone()), BarId::Detects, 0),
            Refusal::DetectsGearOnly,
        ),
        (
            place(Source::Move(clock.clone()), BarId::Trading, 99),
            Refusal::InvalidPlace,
        ),
        (
            place(
                Source::Move(sell.clone()),
                BarId::Panel("Buttons".into()),
                0,
            ),
            Refusal::MissingRow,
        ),
        (
            place(Source::Add("future.key"), BarId::Trading, 0),
            Refusal::UnknownControl,
        ),
        (
            BarOp::SetCount {
                place: clock,
                count: 1,
            },
            Refusal::NotCounted,
        ),
        (
            BarOp::SetCount {
                place: size.clone(),
                count: 0,
            },
            Refusal::SizeCount,
        ),
        (
            BarOp::SetCount {
                place: size,
                count: 7,
            },
            Refusal::SizeCount,
        ),
        (
            BarOp::SetCount {
                place: sell,
                count: 7,
            },
            Refusal::SellCount,
        ),
        (
            BarOp::Remove(PlaceId("unknown".into())),
            Refusal::MissingPlace,
        ),
    ] {
        assert_eq!(apply(&mut bars, &op, 1), Err(why), "{op:?}");
        assert_eq!(bars, initial, "{op:?}");
    }
}

/// A move between rows keeps the same id. Removal and return must also keep its slot count.
#[test]
fn moving_removing_and_returning_preserve_the_selected_place() {
    let mut bars = derive(&|_| true, 2, 4);
    let sells = id(&bars, SELLS);
    let to_header = place(Source::Move(sells.clone()), BarId::Header, 3);
    apply(&mut bars, &to_header, 7).unwrap();
    let selected = bars.row(&BarId::Header).unwrap()[3].clone();
    assert_eq!(selected.place(), &sells);
    assert_eq!(selected.count(), Some(4));
    let before = bars.clone();
    apply(&mut bars, &BarOp::Remove(sells.clone()), 7).unwrap();
    assert_eq!(bounds(&stored(&bars), &shown), (2, 0));
    let restore = place(Source::Return(selected), BarId::Header, 3);
    apply(&mut bars, &restore, 90).unwrap();
    assert_eq!(bars, before);
    assert_eq!(apply(&mut bars, &restore, 7), Err(Refusal::DuplicatePlace));
    let shift = place(Source::Move(sells.clone()), BarId::Header, 5);
    apply(&mut bars, &shift, 7).unwrap();
    assert_eq!(bars.row(&BarId::Header).unwrap()[5].place(), &sells);
    let sizes = id(&bars, SIZES);
    apply(
        &mut bars,
        &place(Source::Move(sizes.clone()), BarId::Header, 3),
        9,
    )
    .unwrap();
    assert_eq!(bars.row(&BarId::Header).unwrap()[3].place(), &sizes);
}

/// Copying one panel must not couple counts or removals across two instances.
#[test]
fn copied_panels_are_independent_and_collisions_are_replayable() {
    let mut bars = derive(&|_| false, 1, 0);
    let before = bars.clone();
    let create = BarOp::CreatePanel {
        name: "Buttons".into(),
        source: Some(Source::Add(SELLS)),
    };
    let created = apply(&mut bars, &create, 4).unwrap();
    assert_eq!(created.undo, before);
    assert_eq!(bars.row(&BarId::Panel("Buttons".into())).unwrap().len(), 1);
    let first = id(&bars, SELLS);
    let count = |place: &PlaceId, count| BarOp::SetCount {
        place: place.clone(),
        count,
    };
    apply(&mut bars, &count(&first, 2), 5).unwrap();
    let start = bars.clone();
    let panel = String::from("Buttons~abcd");
    let copy = BarOp::DuplicatePanel {
        source: "Buttons".into(),
        name: panel.clone(),
    };
    apply(&mut bars, &copy, 6).unwrap();
    let mut replay = start.clone();
    apply(&mut replay, &copy, 6).unwrap();
    assert_eq!(bars, replay);
    let mut other = start;
    apply(&mut other, &copy, 8).unwrap();
    assert_ne!(other, bars);
    let row = BarId::Panel(panel.clone());
    let second = bars.row(&row).unwrap()[0].place().clone();
    assert_ne!(second, first);
    assert!(second.as_str().starts_with("trading.sell_buttons~"));
    assert_eq!(bars.find(&second).unwrap().1.count(), Some(2));
    apply(&mut bars, &count(&second, 5), 6).unwrap();
    assert_eq!(bounds(&stored(&bars), &shown), (1, 5));
    assert!(!hotkey_silenced(&stored(&bars), true, SELLS, 4, &shown));
    assert!(hotkey_silenced(&stored(&bars), true, SELLS, 5, &shown));
    assert_eq!(bars.find(&first).unwrap().1.count(), Some(2));
    assert_eq!(apply(&mut bars, &copy, 6), Err(Refusal::DuplicatePanel));
    let third = BarOp::DuplicatePanel {
        source: "Buttons".into(),
        name: "Buttons~efgh".into(),
    };
    apply(&mut bars, &third, 6).unwrap();
    assert_ne!(
        bars.row(&BarId::Panel("Buttons~efgh".into())).unwrap()[0].place(),
        &second
    );
    let adjacent = place(Source::Duplicate(second.clone()), row.clone(), 1);
    apply(&mut bars, &adjacent, 6).unwrap();
    let siblings = bars.row(&row).unwrap();
    assert_eq!(siblings.len(), 2);
    assert_ne!(siblings[0].place(), siblings[1].place());
    assert_eq!(siblings[1].count(), Some(5));
    apply(
        &mut bars,
        &place(Source::Move(first.clone()), row.clone(), 0),
        9,
    )
    .unwrap();
    assert!(
        bars.row(&BarId::Panel("Buttons".into()))
            .unwrap()
            .is_empty()
    );
    assert_eq!(bars.row(&row).unwrap()[0].place(), &first);
    apply(
        &mut bars,
        &place(Source::Move(second.clone()), BarId::Trading, 0),
        9,
    )
    .unwrap();
    apply(&mut bars, &count(&second, 0), 6).unwrap();
    assert!(!bars.find(&second).unwrap().1.shown());
    assert_eq!(bounds(&stored(&bars), &shown), (1, 5));
    let json = serde_json::to_string(&bars).unwrap();
    assert_eq!(serde_json::from_str::<BarsSection>(&json).unwrap(), bars);
}

/// A disabled sell strip is editable. Returning it to a row must actually show the buttons.
#[test]
fn returning_an_empty_sell_strip_restores_six_and_retains_its_identity() {
    let mut bars = derive(&|_| true, 3, 5);
    let sell = id(&bars, SELLS);
    let disable = BarOp::SetCount {
        place: sell.clone(),
        count: 0,
    };
    apply(&mut bars, &disable, 3).unwrap();
    assert_eq!(bounds(&stored(&bars), &shown), (3, 0));
    let disabled = bars.find(&sell).unwrap().1.clone();
    apply(
        &mut bars,
        &place(Source::Move(sell.clone()), BarId::Chart, 0),
        4,
    )
    .unwrap();
    assert_eq!(bars.find(&sell).unwrap().1.count(), Some(6));
    apply(&mut bars, &BarOp::Remove(sell.clone()), 5).unwrap();
    apply(
        &mut bars,
        &place(Source::Return(disabled), BarId::Trading, 0),
        6,
    )
    .unwrap();
    assert_eq!(bars.find(&sell).unwrap().1.count(), Some(6));
}

/// A visible size or sell slot in any placement survives a shorter neighbouring strip.
#[test]
fn size_bounds_follow_the_longest_placement_across_the_top_two_rows() {
    let mut bars = derive(&|_| true, 2, 0);
    let first = id(&bars, SIZES);
    let op = place(Source::Duplicate(first.clone()), BarId::Header, 3);
    let second = apply(&mut bars, &op, 1).unwrap().place.unwrap();
    apply(
        &mut bars,
        &BarOp::SetCount {
            place: second.clone(),
            count: 5,
        },
        2,
    )
    .unwrap();
    assert_eq!(bounds(&stored(&bars), &shown), (5, 0));
    assert!(!hotkey_silenced(&stored(&bars), true, SIZES, 4, &shown));
    assert!(hotkey_silenced(&stored(&bars), true, SIZES, 5, &shown));
    apply(&mut bars, &BarOp::Remove(second), 3).unwrap();
    assert_eq!(bounds(&stored(&bars), &shown), (2, 0));
    assert_eq!(bars.find(&first).unwrap().1.count(), Some(2));
}

/// Mix every gesture with random placements and destinations, then undo every accepted step.
#[test]
fn random_steps_undo_to_each_prior_wire_image() {
    use crate::config::presets::sections::bars::controls::GATHER;
    let mut bars = derive(&|key| key != GATHER, 3, 5);
    let start = bars.clone();
    let mut history = Vec::new();
    let mut removed = Vec::new();
    let mut seed = 49_u64;
    let mut covered = [false; 10];
    for step in 0..192 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let pick = (seed >> 32) as usize;
        let candidates: Vec<_> = bars
            .items()
            .filter(|(_, item)| {
                !PINNED.contains(&item.key())
                    && !REQUIRED.contains(&item.key())
                    && item.key() != GATHER
            })
            .map(|(_, item)| item.place().clone())
            .collect();
        let selected = candidates[pick % candidates.len()].clone();
        let panels: Vec<_> = bars
            .0
            .keys()
            .filter_map(|row| match row {
                BarId::Panel(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        let next_name = || format!("Buttons~{step:04x}");
        let choice = pick % covered.len();
        let op = match choice {
            0 => BarOp::CreatePanel {
                name: next_name(),
                source: Some(Source::Move(selected)),
            },
            1 => place(Source::Duplicate(selected), BarId::Trading, 0),
            2 => place(Source::Move(selected), BarId::Header, 3),
            3 if candidates.len() > 5 => {
                removed.push(bars.find(&selected).unwrap().1.clone());
                BarOp::Remove(selected)
            }
            4 if !removed.is_empty() => {
                place(Source::Return(removed.pop().unwrap()), BarId::Chart, 0)
            }
            5 if !bars.items().any(|(_, i)| i.key() == GATHER) => {
                place(Source::Add(GATHER), BarId::Trading, 0)
            }
            6 => BarOp::SetCount {
                place: id(&bars, SIZES),
                count: 1 + (seed as usize % 6),
            },
            7 => BarOp::CreatePanel {
                name: next_name(),
                source: None,
            },
            8 if !panels.is_empty() => BarOp::DuplicatePanel {
                source: panels[pick % panels.len()].clone(),
                name: next_name(),
            },
            9 if !panels.is_empty() => BarOp::RemovePanel(panels[pick % panels.len()].clone()),
            _ => continue,
        };
        let prior = serde_json::to_string(&bars).unwrap();
        match apply(&mut bars, &op, seed) {
            Ok(step) => {
                covered[choice] = true;
                history.push((step.undo, prior));
            }
            Err(Refusal::SamePlace) => assert_eq!(serde_json::to_string(&bars).unwrap(), prior),
            Err(error) => panic!("unexpected {error:?} at {op:?}"),
        }
    }
    assert_eq!(covered, [true; 10]);
    assert!(history.len() > 64);
    for (undo, prior) in history.into_iter().rev() {
        bars = undo;
        assert_eq!(serde_json::to_string(&bars).unwrap(), prior);
    }
    assert_eq!(bars, start);
}
