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
    if depth == 0 || next() % 3 == 0 {
        return panel(if next() % 2 == 0 {
            "ChartTabs"
        } else {
            "Orders"
        });
    }
    let axis = if next() % 2 == 0 {
        Axis::Horizontal
    } else {
        Axis::Vertical
    };
    let children = (0..2 + next() % 3)
        .map(|_| {
            let f = (next() % 2 == 0).then(|| (next() % 100) as f32 / 100.);
            (tree(next, depth - 1), f)
        })
        .collect();
    split(axis, children)
}

/// Every split touches its boundaries and each child touches the next.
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
        let slots = allocate(&root, area, 0.);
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
                    cursor = r[d] + r[d + 2];
                }
                (cursor - slot.rect[d] - slot.rect[d + 2]).abs() < 0.002
            }));
        }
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
