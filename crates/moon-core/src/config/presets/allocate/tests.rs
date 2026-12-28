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

/// In a squeezed row the displaced pair share their former sum by released pixels.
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
        assert!((children[i].1.expect("sized") - pixels * 0.6 / 920.).abs() < 1e-6);
    }
    assert_eq!(children[2].1, Some(0.3));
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
