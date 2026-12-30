//! Slot and shortcut eligibility across disabled, covered and duplicated placements.

use super::*;
use crate::config::presets::sections::bars::controls::{FIGURES, STRATEGY};

/// A covered strip stays reachable. An off strip releases its slots and hidden commands.
#[test]
fn disabling_a_chart_releases_its_sells_strategy_and_figure_shortcuts() {
    let mut bars = derive(&|_| true, 4, 6);
    for key in [SELLS, STRATEGY] {
        let op = place(Source::Move(id(&bars, key)), BarId::Chart, 0);
        apply(&mut bars, &op, 2).unwrap();
    }
    for status in [RowState::Off, RowState::BehindTab, RowState::Shown] {
        let state = |_: &BarId| status;
        let off = status == RowState::Off;
        assert_eq!(bounds(&stored(&bars), &state), (4, if off { 0 } else { 6 }));
        for key in [SELLS, STRATEGY, FIGURES] {
            assert_eq!(
                hotkey_silenced(&stored(&bars), true, key, 4, &state),
                off,
                "{key}"
            );
            assert!(!hotkey_silenced(&stored(&bars), false, key, 4, &state));
        }
    }
}

/// Copies in different hosts can expose different prefixes. The largest enabled prefix wins.
#[test]
fn only_enabled_sell_strips_set_the_maximum() {
    let mut bars = derive(&|_| true, 6, 6);
    let sell = id(&bars, SELLS);
    let create = BarOp::CreatePanel {
        name: "Buttons".into(),
        source: Some(Source::Move(sell.clone())),
    };
    apply(&mut bars, &create, 4).unwrap();
    let duplicate = place(Source::Duplicate(sell), BarId::Chart, 0);
    let second = apply(&mut bars, &duplicate, 5).unwrap().place.unwrap();
    apply(
        &mut bars,
        &BarOp::SetCount {
            place: second,
            count: 2,
        },
        6,
    )
    .unwrap();
    let off = |row: &BarId| match row {
        BarId::Panel(_) => RowState::Off,
        _ => RowState::BehindTab,
    };
    assert_eq!(bounds(&stored(&bars), &off), (6, 2));
    assert!(!hotkey_silenced(&stored(&bars), true, SELLS, 1, &off));
    assert!(hotkey_silenced(&stored(&bars), true, SELLS, 2, &off));
    assert_eq!(bounds(&stored(&bars), &shown), (6, 6));
    let visible_copy = place(Source::Duplicate(id(&bars, FIGURES)), BarId::Trading, 0);
    apply(&mut bars, &visible_copy, 7).unwrap();
    assert!(!hotkey_silenced(&stored(&bars), true, FIGURES, 0, &|_| {
        RowState::Off
    }));
}
