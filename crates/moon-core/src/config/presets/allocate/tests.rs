//! Tiling invariants independent of split preferences.

use super::*;

/// A flexible leaf in a generated tree.
fn panel(name: &str) -> PresetNode {
    PresetNode::Panel {
        name: name.into(),
        fixed_px: None,
        bare: false,
    }
}

/// The editor draws the tab strip inside the allocated slot. A mixed strip keeps the
/// larger requirement and an ungrouped own block keeps its original minimum.
#[test]
fn tabbed_own_faces_keep_their_full_minimum_below_the_strip() {
    for (name, body) in [("Tile", 60.), ("Button", 36.)] {
        let tabs = PresetNode::Tabs {
            panels: vec![name.into(), format!("{name}~copy")],
            active: Some(name.into()),
        };
        assert_eq!(minimum(&panel(name), 8.)[1], body);
        assert_eq!(minimum(&tabs, 8.)[1], body + 30.);
        let row = split(Axis::Vertical, vec![(tabs, None), (panel("Orders"), None)]);
        assert_eq!(required(&row, 8.)[1], 30. + body + 8. + 112.);
    }
}

/// Make a split whose children may carry fractions.
fn split(axis: Axis, children: Vec<(PresetNode, Option<f32>)>) -> PresetNode {
    PresetNode::Split {
        axis,
        fixed_px: None,
        children,
    }
}

/// Reproducible mixed axes and fractions with no runtime RNG dependency.
fn tree(next: &mut impl FnMut() -> u32, depth: usize) -> PresetNode {
    if depth == 0 || next().is_multiple_of(3) {
        return panel(if next().is_multiple_of(2) {
            "ChartTabs"
        } else {
            "Orders"
        });
    }
    let axis = if next().is_multiple_of(2) {
        Axis::Horizontal
    } else {
        Axis::Vertical
    };
    let children = (0..2 + next() % 3)
        .map(|_| {
            let f = (next().is_multiple_of(2)).then(|| (next() % 100) as f32 / 100.);
            (tree(next, depth - 1), f)
        })
        .collect();
    split(axis, children)
}

/// Omitting or double-counting a divider leaves holes or overlaps in nested layouts.
#[test]
fn nested_splits_tile_the_parent() {
    let mut seed = 127_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 8
    };
    for _ in 0..500 {
        let root = tree(&mut next, 4);
        let area = [(next() % 4000) as f32, (next() % 2000) as f32];
        check_tiling(&root, area, 0.);
        check_tiling(&root, required(&root, 8.), 8.);
    }
}

/// Check the first and last edges and the exact distance between neighbouring slots.
fn check_tiling(root: &PresetNode, area: [f32; 2], gap: f32) {
    let slots = allocate(root, area, gap);
    assert_eq!(slots[0].rect, [0., 0., area[0], area[1]]);
    for slot in &slots {
        let children = slots
            .iter()
            .filter(|s| s.path.len() == slot.path.len() + 1 && s.path.starts_with(&slot.path))
            .collect::<Vec<_>>();
        if children.is_empty() {
            continue;
        }
        assert!((0..2).any(|d| {
            let mut cursor = slot.rect[d];
            for child in &children {
                let r = child.rect;
                if r[d + 2] < 0.
                    || (r[d] - cursor).abs() > 0.002
                    || r[1 - d] != slot.rect[1 - d]
                    || r[3 - d] != slot.rect[3 - d]
                {
                    return false;
                }
                cursor = r[d] + r[d + 2] + gap;
            }
            (cursor - gap - slot.rect[d] - slot.rect[d + 2]).abs() < 0.004
        }));
    }
}

/// Subtracting the divider before scaling shrinks a user's 40 percent column.
#[test]
fn fractions_include_the_gap() {
    let row = split(
        Axis::Horizontal,
        vec![(panel("Orders"), Some(0.4)), (panel("Log"), None)],
    );
    assert_eq!(allocate(&row, [1000., 200.], 8.)[1].rect[2], 400.);
}

/// Forcing both charts to comfort would change a deliberately asymmetric layout.
#[test]
fn chart_wish_beats_comfort() {
    let row = split(
        Axis::Horizontal,
        vec![
            (panel("ChartTabs"), Some(0.3)),
            (panel("ChartTabs~copy"), Some(0.7)),
        ],
    );
    let slots = allocate(&row, [1600., 200.], 0.);
    assert!((slots[1].rect[2] - 480.).abs() < 0.001);
    assert_eq!(slots[2].rect[2], 1120.);
}

/// Distributing unused space equally would stretch the one-line strip.
#[test]
fn spare_room_spares_natural_and_fixed_heights() {
    for height in [None, Some(26.)] {
        let row = split(
            Axis::Vertical,
            vec![
                (
                    PresetNode::Panel {
                        name: "DetectsStrip".into(),
                        fixed_px: height,
                        bare: true,
                    },
                    None,
                ),
                (panel("Log"), Some(0.5)),
                (panel("Orders"), Some(0.4)),
            ],
        );
        let slots = allocate(&row, [600., 1000.], 0.);
        assert_eq!(slots[1].rect[3], 26.);
        assert!((slots[2].rect[3] - 535.7).abs() < 0.001);
    }
}

/// Even the dividers must give way on a narrow host.
#[test]
fn tiny_rows_and_chart_priority() {
    let row = split(
        Axis::Horizontal,
        (0..64).map(|_| (panel("Orders"), None)).collect(),
    );
    for w in [0., 1., 64., 320., 1600., 32000.] {
        let slots = allocate(&row, [w, 60.], 4.);
        assert_eq!(slots.len(), 65);
        assert!(
            slots[1..]
                .iter()
                .all(|s| s.rect[0] + s.rect[2] <= w + 0.001 && (w == 0. || s.rect[2] > 0.))
        );
    }
    let row = split(
        Axis::Horizontal,
        vec![(panel("ChartTabs"), None), (panel("Orders"), Some(0.5))],
    );
    assert_eq!(required(&row, 4.), [864., 180.]);
    for (w, chart) in [(1004., 640.), (864., 640.), (724., 500.), (544., 320.)] {
        assert_eq!(allocate(&row, [w, 200.], 4.)[1].rect[2], chart);
    }
}

/// A subpixel residue at a donor's floor must not rewrite its fraction.
#[test]
fn fractional_spare_is_not_a_donor() {
    let mut children = vec![
        (panel("Orders"), Some(0.35)),
        (panel("Log"), Some(0.1)),
        (panel("News"), Some(0.55)),
    ];
    let mut lengths = [350., 220.00006, 430.];
    resize_split(
        &mut children,
        Axis::Horizontal,
        1012.,
        6.,
        0,
        400.,
        &mut lengths,
    );
    assert_eq!(lengths, [400., 220.00006, 380.]);
    assert_eq!(children[1].1, Some(0.1));
    let before = children.clone();
    resize_split(
        &mut children,
        Axis::Horizontal,
        1012.,
        6.,
        0,
        420.,
        &mut [400., 220.2, 220.1],
    );
    assert_eq!(children, before);
}

/// A compressed pair must divide its effective budget, including the unclaimed tenth.
#[test]
fn squeezed_pair_divides_only_its_own_budget() {
    let mut children = vec![
        (panel("ChartTabs"), Some(0.1)),
        (panel("ChartTabs~copy"), Some(0.5)),
        (panel("Orders"), Some(0.3)),
    ];
    let mut sizes = [320., 600., 368.];
    resize_split(
        &mut children,
        Axis::Horizontal,
        1300.,
        6.,
        0,
        420.,
        &mut sizes,
    );
    for (i, pixels) in [(0, 420.), (1, 500.)] {
        assert!((children[i].1.expect("sized") - pixels * (2. / 3.) / 920.).abs() < 1e-6);
    }
    assert!((children[2].1.expect("third") - 1. / 3.).abs() < 1e-6);
}

/// Closing the fourth column gives each survivor a tenth even below the first floor.
#[test]
fn closed_slot_is_shared_before_squeezing() {
    let mut children = vec![
        (panel("Orders"), Some(0.1)),
        (panel("Log"), Some(0.3)),
        (panel("News"), Some(0.3)),
    ];
    let (mut pixels, _) = lengths(&children, 0, 1100., 6., false);
    assert!((pixels[0] - 220.).abs() < 0.001, "{pixels:?}");
    resize_split(
        &mut children,
        Axis::Horizontal,
        1100.,
        6.,
        0,
        240.,
        &mut pixels,
    );
    assert!((pixels[0] - 240.).abs() < 0.001);
    assert!((children[2].1.expect("far") - 0.4).abs() < 1e-6);
    assert!((children[0].1.expect("first") - 0.6 * 240. / (240. + pixels[1])).abs() < 1e-6);
}

/// A chart crossing comfort must absorb the same dividers as when it took the rest.
#[test]
fn chart_concession_keeps_both_tables_after_reload() {
    for (index, basis, expected) in [
        (0, 500., [500., 580.8, 273.2]),
        (2, 500., [273.2, 580.8, 500.]),
    ] {
        let mut children = vec![
            (panel("Orders"), Some(0.2)),
            (panel("ChartTabs"), None),
            (panel("Log"), Some(0.2)),
        ];
        let (mut pixels, _) = lengths(&children, 0, 1366., 6., false);
        resize_split(
            &mut children,
            Axis::Horizontal,
            1366.,
            6.,
            index,
            basis,
            &mut pixels,
        );
        let (fresh, _) = lengths(&children, 0, 1366., 6., false);
        assert!(
            fresh
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.01),
            "{fresh:?}"
        );
        assert_eq!(children[2 - index].1, Some(0.2));
        assert!((children[1].1.expect("chart") * 1366. - 592.8).abs() < 0.01);
    }
}

/// Growing past the first column's floor must not switch to a different split.
#[test]
fn spare_shares_are_continuous_at_the_floor() {
    let children = [
        (panel("Orders"), Some(0.1)),
        (panel("Log"), Some(0.3)),
        (panel("News"), Some(0.3)),
    ];
    let (before, _) = lengths(&children, 0, 1159., 6., false);
    let (after, _) = lengths(&children, 0, 1160., 6., false);
    for (a, b) in before.iter().zip(&after) {
        assert!((-0.001..=2.).contains(&(b - a)), "{before:?} -> {after:?}");
    }
}

/// A width-dependent choice of denominator or comfort can move a divider backwards.
/// Sweep every adjacent pair, including minimum, comfort and proportional squeeze.
#[test]
fn random_splits_grow_monotonically() {
    let mut seed = 1981_u32;
    let mut next = |limit: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % limit
    };
    for sample in 0..24 {
        let d = sample % 2;
        let mut children = vec![
            (panel("Orders"), Some(next(30) as f32 / 100.)),
            (
                panel("ChartTabs"),
                (sample % 3 != 0).then(|| next(35) as f32 / 100.),
            ),
            (
                panel(if next(2) == 0 {
                    "ChartTabs~copy"
                } else {
                    "Log"
                }),
                Some(next(25) as f32 / 100.),
            ),
        ];
        if d == 1 {
            children.insert(next(4) as usize, (panel("DetectsStrip"), Some(0.)));
        }
        let mut previous = lengths(&children, d, 500., 6., false).0;
        for width in 501..=3000 {
            let (current, _) = lengths(&children, d, width as f32, 6., false);
            for (a, b) in previous.iter().zip(&current) {
                assert!(
                    (-0.001..=2.).contains(&(b - a)),
                    "{children:?} at {width}: {previous:?} -> {current:?}"
                );
            }
            previous = current;
        }
    }
}

/// A fixed edge changes the denominator for every share, even across a stationary divider.
#[test]
fn fixed_edge_reopens_with_the_undragged_neighbour_at_its_original_length() {
    use crate::config::presets::{DockEngine, PresetTopology};
    for (last, extent, shares, expected) in [
        ("Log", 1312., [0.5, 0.5], [350., 450., 500.]),
        ("ChartTabs", 1600., [0.4, 0.6], [350., 590., 648.]),
    ] {
        let mut fixed = panel("Orders");
        if let PresetNode::Panel { fixed_px, .. } = &mut fixed {
            *fixed_px = Some(300.);
        }
        let mut row = vec![
            (fixed, Some(0.)),
            (panel("Assets"), Some(shares[0])),
            (panel(last), Some(shares[1])),
        ];
        let mut current = lengths(&row, 0, extent, 6., false).0;
        resize_split(
            &mut row,
            Axis::Horizontal,
            extent,
            6.,
            0,
            350.,
            &mut current,
        );
        for (length, px) in current.iter().zip(expected) {
            assert!((length - px).abs() < 0.01, "{current:?}");
        }
        let tree = PresetTopology {
            engine: Some(DockEngine::Editor),
            center: split(Axis::Horizontal, row),
            ..Default::default()
        };
        let saved = serde_json::to_string(&tree).unwrap();
        let reopened: PresetTopology = serde_json::from_str(&saved).unwrap();
        assert_eq!(reopened.engine, Some(DockEngine::Editor));
        for (slot, px) in allocate(&reopened.center, [extent, 600.], 6.)[1..]
            .iter()
            .zip(expected)
        {
            assert!(
                (slot.rect[2] - px).abs() < 0.01,
                "{last}: {slot:?} expected {px}"
            );
        }
    }
}

/// Charging the gaps and strip to ordinary rows would distort the requested ratio.
#[test]
fn full_rows_share_only_remaining_height() {
    for fixed in [None, Some(26.)] {
        let mut strip = panel("DetectsStrip");
        if let PresetNode::Panel { fixed_px, .. } = &mut strip {
            *fixed_px = fixed;
        }
        let column = split(
            Axis::Vertical,
            vec![
                (strip, Some(0.)),
                (panel("Orders"), Some(0.4)),
                (panel("Log"), Some(0.6)),
            ],
        );
        let slots = allocate(&column, [1200., 1038.], 6.);
        assert_eq!(slots[1].rect[3], 26.);
        assert!((slots[2].rect[3] - 400.).abs() < 0.01);
        assert!((slots[3].rect[3] - 600.).abs() < 0.01);
    }
}
