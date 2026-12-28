//! Native divider edits must survive both the preset codec and a second projection.

use super::super::{bridge, topology::named_pixels};
use super::{panel, strip::Stage};
use moon_core::config::presets::{
    Axis, DockEngine, PresetMode, PresetNode as Node, PresetTopology, codec,
};
use moon_ui::DockTopologyNode as Live;

/// Build a portable row, leaving unspecified preferences flexible.
fn row(names: &[&str], fractions: &[Option<f32>]) -> PresetTopology {
    PresetTopology {
        engine: Some(DockEngine::Editor),
        center: Node::Split {
            axis: Axis::Horizontal,
            fixed_px: None,
            children: names
                .iter()
                .zip(fractions)
                .map(|(n, f)| (panel(n), *f))
                .collect(),
        },
        ..Default::default()
    }
}

/// Targets in the native dock omit one basis and use a prefix for interior handles.
fn release(
    local: &mut bridge::Projection,
    index: usize,
    delta: f32,
    extent: f32,
) -> PresetTopology {
    let mut live = local.layout.clone();
    let before = drawn(&live.center, extent);
    let Live::Split { sizes, .. } = &mut live.center else {
        panic!("split")
    };
    let last = index + 1 == sizes.len();
    let prefix = if last {
        0.
    } else {
        before[..index].iter().sum::<f32>() + 6. * index as f32
    };
    sizes[index] = Some(prefix + before[index] + delta);
    round_trip(&local.capture(named_pixels(&live)))
}

/// Read each portable choice in position order, including any flexible remainder.
fn shares(tree: &PresetTopology) -> Vec<Option<f32>> {
    let Node::Split { children, .. } = &tree.center else {
        panic!("split")
    };
    children.iter().map(|(_, f)| *f).collect()
}

/// A long drag after closing a column must survive a fresh fit at every scale.
#[test]
fn random_closed_columns_restore_released_lengths() {
    let mut seed = 7521_u32;
    for trial in 0..80 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let width = 1500. + (seed % 4000) as f32 / 5.;
        let mut tree = row(
            &["Orders", "Assets", "Log"],
            &[Some(0.25), Some(0.25), Some(0.5)],
        );
        tree.retain_panels(|n| n != "Log");
        let mut local = bridge::Projection::new(tree, [width, 900.]);
        let index = trial % 2;
        let end = 240. + (seed >> 16) as f32 / 1000.;
        let before = drawn(&local.layout.center, width);
        let saved = release(&mut local, index, end - before[index], width);
        for scale in [1., 1.4, 2., 1.] {
            let w = width * scale;
            let lengths = drawn(&bridge::project(&saved, [w, 900.]).center, w);
            let gap = if index == 0 { 6. } else { 0. };
            let target = (end + gap) * scale - gap;
            assert!(
                (lengths[index] - target).abs() < 0.01,
                "{lengths:?} vs {target}"
            );
            assert!((lengths[1 - index] - (w - 6. - target)).abs() < 0.01);
        }
    }
}

/// A strip borrows from its neighbour, leaving the flexible chart alone after reload.
#[test]
fn random_strip_releases_save_the_paying_table() {
    let mut seed = 7947_u32;
    for _ in 0..60 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let height = 1000. + (seed % 5000) as f32 / 5.;
        let mut tree = row(
            &["ChartTabs", "Orders", "DetectsStrip"],
            &[None, Some(0.4), Some(0.)],
        );
        let Node::Split { axis, .. } = &mut tree.center else {
            panic!("column")
        };
        *axis = Axis::Vertical;
        let mut local = bridge::Projection::new(tree, [1200., height]);
        let increase = 110. + (seed >> 16) as f32 / 1000.;
        for delta in [increase, -25., 45.] {
            let before = drawn(&local.layout.center, height);
            let saved = release(&mut local, 2, delta, height);
            assert_eq!(shares(&saved)[0], None);
            let strip = before[2] + delta;
            let table = before[1] - delta;
            for scale in [1., 1.4, 2., 1.] {
                let h = height * scale;
                let actual = drawn(&bridge::project(&saved, [1200., h]).center, h);
                let expected = [h - 12. - strip - table * scale, table * scale, strip];
                assert!(
                    actual
                        .iter()
                        .zip(expected)
                        .all(|(a, b)| (a - b).abs() < 0.01),
                    "{actual:?} vs {expected:?}"
                );
            }
        }
    }
}

/// Assign spare space once without moving distant columns on subsequent releases.
/// Check each boundary repeatedly, including a detached fifth slot and a fixed strip.
#[test]
fn random_fractional_releases_preserve_budgets() {
    let mut seed = 1559_u32;
    let mut next = |limit: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % limit
    };
    for trial in 0..100 {
        let variant = trial % 5;
        let strip = variant == 4;
        let detached = variant == 2;
        let extent = 1850.2 + next(600) as f32;
        let host = if strip {
            [1400., extent]
        } else {
            [extent, 900.]
        };
        let first = 0.18 + next(5) as f32 / 100.;
        let mut tree = row(
            &["Orders", "Assets", "Log", "News"],
            &[
                Some(first),
                Some(0.45 - first),
                Some(0.2),
                match variant {
                    0 => Some(0.35),
                    3 => None,
                    _ => Some(0.15),
                },
            ],
        );
        if strip && let Node::Split { axis, children, .. } = &mut tree.center {
            *axis = Axis::Vertical;
            children[3] = (panel("DetectsStrip"), Some(0.));
            children[2].1 = Some(0.55);
        }
        let mut reference = tree.clone();
        if detached && let Node::Split { children, .. } = &mut reference.center {
            children.push((panel("Report"), Some(0.2)));
        }
        let mut local = bridge::Projection::new(tree.clone(), host);
        for i in [0, 1, 3, 1, 0, 3] {
            let j = if i == 3 { 2 } else { i + 1 };
            let mut old = shares(&tree);
            if matches!(variant, 1 | 2) {
                let unused = (1. - old.iter().flatten().sum::<f32>()) / 4.;
                if unused > 1e-6 {
                    for f in old.iter_mut().flatten() {
                        *f += unused;
                    }
                }
            }
            let mut expected = drawn(&local.layout.center, extent);
            let fixed_drag = strip && i == 3;
            let room = if strip {
                extent - 18. - expected[3]
            } else {
                extent
            };
            let delta = if fixed_drag {
                120. + next(25) as f32
            } else {
                23.8 - next(16) as f32
            };
            expected[i] += delta;
            expected[j] -= delta;
            let saved = release(&mut local, i, delta, extent);
            let values = shares(&saved);
            let actual = drawn(&local.layout.center, extent);
            for k in 0..4 {
                assert!(
                    (actual[k] - expected[k]).abs() < 0.01,
                    "{actual:?} vs {expected:?}"
                );
                if fixed_drag || (k != i && k != j) {
                    assert_eq!(values[k], old[k]);
                } else if let Some(f) = old[k] {
                    let change = if k == i { delta } else { -delta };
                    assert!(
                        (values[k].expect("fraction") - f - change / room).abs() < 1e-6,
                        "{old:?} -> {values:?} at {i}, {delta}/{room}"
                    );
                } else {
                    assert_eq!(values[k], None);
                }
            }
            if detached {
                reference = round_trip(&super::super::slots::keep(
                    saved.clone(),
                    reference,
                    &["Report".into()],
                    host,
                ));
                assert_eq!(shares(&reference)[4], Some(0.2));
                for (stored, visible) in shares(&reference).iter().zip(&values) {
                    assert!(
                        (stored.expect("stored") + 0.05 - visible.expect("visible")).abs() < 1e-6
                    );
                }
            }
            for length in [3100.4, 4730.8] {
                let area = if strip {
                    [1400., length]
                } else {
                    [length, 900.]
                };
                let before = drawn(&bridge::project(&tree, area).center, length);
                let after = drawn(&bridge::project(&saved, area).center, length);
                for k in 0..4 {
                    if k != i && k != j {
                        let target = if fixed_drag {
                            before[k] - delta * old[k].expect("sized")
                        } else {
                            before[k]
                        };
                        assert!((target - after[k]).abs() < 0.01, "{before:?} -> {after:?}");
                    }
                }
            }
            tree = saved;
        }
    }
}

/// Exercise repeated edits against the previous release, including a compressed chart pair,
/// fixed strips and side docks. The large peer has space for each untouched explicit wish.
#[test]
fn mixed_drag_sequences_keep_window_local_lengths() {
    let mut seed = 7463_u32;
    let mut next = |limit: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % limit
    };
    for trial in 0..180 {
        let vertical = trial % 3 == 0;
        let both = trial % 3 == 1;
        let mut tree = if vertical {
            row(
                &["Orders", "Log", "DetectsStrip"],
                &[Some(0.35), Some(0.65), Some(0.)],
            )
        } else {
            row(
                &["ChartTabs", "ChartTabs~copy", "Orders"],
                &[None, (next(2) == 0).then_some(0.25), Some(0.3)],
            )
        };
        if let Node::Split { axis, .. } = &mut tree.center
            && vertical
        {
            *axis = Axis::Vertical;
        }
        let length = if vertical { 720. } else { 1100. } + next(300) as f32;
        let side = if both {
            Some((panel("Assets"), 0.1))
        } else {
            None
        };
        tree.left = side;
        tree.right = Some((panel("News"), 0.1));
        let host = [
            if vertical {
                1600.
            } else {
                length + if both { 452. } else { 226. }
            },
            length,
        ];
        let peer_host = [6400., 3000.];
        let mut local = bridge::Projection::new(tree.clone(), host);
        for step in 0..6 {
            let mut live = local.layout.clone();
            let peer_before = bridge::project(&tree, peer_host);
            if step == 5 {
                let left = both && next(2) == 0;
                let side = if left {
                    &mut live.left
                } else {
                    &mut live.right
                };
                let end = 240. + next(120) as f32;
                side.as_mut().expect("side").size = end;
                let saved = round_trip(&local.capture(named_pixels(&live)));
                assert_eq!(saved.center, tree.center);
                let actual = if left {
                    &local.layout.left
                } else {
                    &local.layout.right
                };
                assert!((actual.as_ref().expect("side").size - end).abs() <= 1.);
                let peer = bridge::project(&saved, peer_host);
                assert_eq!(
                    if left { peer.right } else { peer.left },
                    if left {
                        peer_before.right
                    } else {
                        peer_before.left
                    }
                );
                break;
            }
            let mut expected = drawn(&live.center, length);
            let floor = if vertical { 112. } else { 320. };
            let pool = expected[0] + expected[1];
            let end = floor + (pool - 2. * floor) * next(101) as f32 / 100.;
            if (end - expected[0]).abs() <= 0.5 {
                continue;
            }
            expected[0] = end;
            expected[1] = pool - end;
            let Live::Split { sizes, .. } = &mut live.center else {
                panic!("split")
            };
            sizes[0] = Some(end);
            let saved = round_trip(&local.capture(named_pixels(&live)));
            let Node::Split { children: old, .. } = &tree.center else {
                panic!("split")
            };
            let Node::Split { children, .. } = &saved.center else {
                panic!("split")
            };
            assert_eq!(children[2], old[2]);
            assert_eq!((&saved.left, &saved.right), (&tree.left, &tree.right));
            let actual = drawn(&local.layout.center, length);
            assert!(
                actual
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| (a - b).abs() <= 1.),
                "{actual:?} vs {expected:?}"
            );
            let peer = bridge::project(&saved, peer_host);
            let peer_length = if vertical {
                peer_host[1]
            } else if both {
                5108.
            } else {
                5754.
            };
            let far = |layout: &moon_ui::DockTopologyByName| drawn(&layout.center, peer_length)[2];
            assert!((far(&peer) - far(&peer_before)).abs() <= 1., "{saved:?}");
            assert_eq!(local.capture(named_pixels(&local.layout)), saved);
            tree = saved;
        }
    }
}

/// A detached column must keep its share through every drag of its sized neighbours.
#[test]
fn detached_and_closed_budgets_survive_repeated_drags() {
    let host = [1600., 900.];
    let mut full = row(&["Orders", "Assets", "Log", "News"], &[Some(0.25); 4]);
    let mut visible = full.clone();
    visible.retain_panels(|n| n != "Assets");
    let mut local = bridge::Projection::new(visible, host);
    for delta in [48., -48., 48., -48., 48., -48.] {
        let changed = release(&mut local, 0, delta, host[0]);
        let kept = round_trip(&super::super::slots::keep(
            changed.clone(),
            full,
            &["Assets".into()],
            host,
        ));
        assert_eq!(shares(&kept)[1], Some(0.25));
        assert_eq!(shares(&kept)[3], Some(0.25));
        assert!((shares(&changed).iter().flatten().sum::<f32>() - 1.).abs() < 1e-6);
        let mut restored = kept.clone();
        restored.retain_panels(|n| n != "Assets");
        let after = drawn(&bridge::project(&restored, host).center, host[0]);
        let released = drawn(&local.layout.center, host[0]);
        assert!(
            after
                .iter()
                .zip(released)
                .all(|(a, b)| (a - b).abs() < 0.01)
        );
        full = kept;
    }
}

/// A closed column's space belongs equally to all survivors before the first drag.
#[test]
fn closed_column_leaves_unchanged_peer_width() {
    let mut tree = row(&["Orders", "Assets", "Log", "News"], &[Some(0.25); 4]);
    tree.retain_panels(|n| n != "Log");
    let mut local = bridge::Projection::new(tree.clone(), [1600., 900.]);
    let saved = release(&mut local, 0, 80., 1600.);
    for width in [1600., 2400., 3500.] {
        let far = |t| drawn(&bridge::project(t, [width, 900.]).center, width)[2];
        assert!((far(&saved) - far(&tree)).abs() < 0.01);
    }
    let f = shares(&saved);
    assert!(
        (f[0].expect("first") - (1. / 3. + 0.05)).abs() < 1e-6
            && (f[1].expect("second") - (1. / 3. - 0.05)).abs() < 1e-6
    );
    assert!((f[2].expect("last") - 1. / 3.).abs() < 1e-6);
}

/// A hidden reservation yields once, never paying for a narrower drag or below its floor.
#[test]
fn detached_reservation_yields_only_the_excess() {
    let host = [1200., 900.];
    let mut full = row(&["Orders", "Assets", "Log"], &[None, Some(0.5), Some(0.5)]);
    for (width, reserved) in [
        (894., 0.255),
        (600., 0.255),
        (894., 0.255),
        (974., 226. / 1200.),
    ] {
        let mut visible = full.clone();
        visible.retain_panels(|n| n != "Log");
        let mut local = bridge::Projection::new(visible, host);
        let delta = width - drawn(&local.layout.center, 1200.)[1];
        let changed = release(&mut local, 1, delta, 1200.);
        full = round_trip(&super::super::slots::keep(
            changed,
            full,
            &["Log".into()],
            host,
        ));
        let f = shares(&full);
        assert_eq!(f[0], None);
        assert!((f[1].expect("visible") - width / 1200.).abs() < 1e-6);
        assert!((f[2].expect("hidden") - reserved).abs() < 1e-6);
    }
}

/// A hidden chart's minimum caps the new visible fraction without billing the other column.
#[test]
fn detached_chart_limits_a_moving_remainder() {
    let host = [1200., 900.];
    let full = row(
        &["Orders", "Assets", "ChartTabs"],
        &[None, Some(0.5), Some(0.5)],
    );
    let mut visible = full.clone();
    visible.retain_panels(|n| n != "ChartTabs");
    let mut local = bridge::Projection::new(visible, host);
    let changed = release(&mut local, 1, 350., 1200.);
    let kept = round_trip(&super::super::slots::keep(
        changed,
        full,
        &["ChartTabs".into()],
        host,
    ));
    let f = shares(&kept);
    assert_eq!(f[0], None);
    assert!((f[1].expect("visible") * 1200. - 880.).abs() < 0.01);
    assert!((f[2].expect("hidden") * 1200. - 320.).abs() < 0.01);
}

/// A cap on the journal entry must not make a local release look like a second drag.
#[test]
fn capped_hidden_slot_keeps_the_release() {
    use moon_ui::{DockAreaState, PanelInfo, PanelState};
    let host = [1200., 900.];
    let full = row(
        &["Orders", "Assets", "ChartTabs"],
        &[None, Some(0.5), Some(0.5)],
    );
    let mut visible = full.clone();
    visible.retain_panels(|n| n != "ChartTabs");
    let mut projection = bridge::Projection::new(visible, host);
    let dump = DockAreaState {
        center: PanelState::new("")
            .child(PanelState::new("Orders"))
            .child(PanelState::new("Assets"))
            .info(PanelInfo::stack(vec![0., 950.], true)),
        ..Default::default()
    };
    let detached = ["ChartTabs".into()];
    let kept = round_trip(&projection.snapshot(&dump, &detached, full));
    let mut stored = kept.clone();
    stored.retain_panels(|n| n != "ChartTabs");
    assert!((shares(&stored)[1].expect("capped") * 1200. - 880.).abs() < 0.01);
    assert_eq!(projection.tree, stored);
    assert!((drawn(&projection.layout.center, 1200.)[1] - 950.).abs() < 0.01);
    assert_eq!(projection.snapshot(&dump, &detached, kept.clone()), kept);
}

/// A compressed peer can squeeze the third slot but must recover it at a wider size.
#[test]
fn peer_recovers_its_wish_and_flexible_pairs_create_sizes() {
    let mut local = bridge::Projection::new(
        row(&["Orders", "Assets", "Log"], &[Some(1. / 3.); 3]),
        [1500., 900.],
    );
    let saved = release(&mut local, 0, -240., 1500.);
    let f = shares(&saved);
    assert!((f[0].expect("first") - 0.17333333).abs() < 1e-6);
    assert!((f[1].expect("second") - 0.49333333).abs() < 1e-6);
    assert_eq!(f[2], Some(1. / 3.));
    let peer = |w| drawn(&bridge::project(&saved, [w, 900.]).center, w);
    assert!(peer(900.)[2] < 300.);
    assert!((peer(2400.)[2] - 800.).abs() < 0.01);
    let mut local =
        bridge::Projection::new(row(&["Orders", "Assets", "Log"], &[None; 3]), [1500., 900.]);
    let saved = release(&mut local, 0, 54., 1500.);
    let f = shares(&saved);
    assert!((f[0].expect("first") * 1500. - 550.).abs() < 0.01);
    assert!((f[1].expect("second") * 1500. - 442.).abs() < 0.01);
    assert_eq!(f[2], None);
}

/// A side already pinned by the centre must not lose its larger portable wish.
#[test]
fn clamped_side_keeps_wish() {
    let mut tree = PresetTopology {
        engine: Some(DockEngine::Editor),
        center: panel("ChartTabs"),
        right: Some((panel("Log"), 0.8)),
        ..Default::default()
    };
    for d in 0..2 {
        let mut local = bridge::Projection::new(tree.clone(), [1000., 500.]);
        let mut live = local.layout.clone();
        let edge = if d == 0 {
            &mut live.right
        } else {
            &mut live.bottom
        };
        edge.as_mut().expect("edge").size = 950.;
        assert_eq!(local.capture(named_pixels(&live)), tree);
        tree.bottom = tree.right.take();
    }
}

/// A simultaneous tab move must win over the old strip in the saved pixel projection.
#[test]
fn moved_tab_survives_simultaneous_drag() {
    let mut tree = row(&["Orders", "Log"], &[Some(0.5); 2]);
    let Node::Split { children, .. } = &mut tree.center else {
        panic!("split")
    };
    children[0].0 = Node::Tabs {
        panels: vec!["Orders".into(), "News".into()],
        active: None,
    };
    let host = [1500., 900.];
    let mut local = bridge::Projection::new(tree, host);
    let mut live = local.layout.clone();
    let Live::Split { items, sizes, .. } = &mut live.center else {
        panic!("split")
    };
    items[0] = Live::Panel {
        name: "Orders".into(),
    };
    items[1] = Live::Tabs {
        names: vec!["Log".into(), "News".into()],
    };
    sizes[1] = Some(650.);
    let out = round_trip(&local.capture(named_pixels(&live)));
    assert_eq!(out.panel_names(), ["Orders", "Log", "News"]);
    assert_eq!(local.layout, bridge::project(&out, host));
}

/// A bottom dock must not refit a squeezed horizontal row.
#[test]
fn perpendicular_drags_keep_held_lengths_outer() {
    perpendicular_release(false);
}

/// Resizing the parent must not refit a nested row whose width stayed the same.
#[test]
fn perpendicular_drags_keep_held_lengths_inner() {
    perpendicular_release(true);
}

/// Compare native bases before and after the perpendicular gesture.
fn perpendicular_release(nested: bool) {
    let host = [1320., 1000.];
    let mut tree = row(
        &["ChartTabs", "ChartTabs~copy", "Orders"],
        &[Some(0.1), Some(0.5), Some(0.4)],
    );
    if nested {
        tree.center = Node::Split {
            axis: Axis::Vertical,
            fixed_px: None,
            children: vec![(tree.center, None), (panel("Log"), Some(0.25))],
        };
    } else {
        tree.bottom = Some((panel("Log"), 0.25));
    }
    let mut local = bridge::Projection::new(tree, host);
    let mut live = local.layout.clone();
    let Live::Split { items, sizes, .. } = &mut live.center else {
        panic!("split")
    };
    let row = if nested {
        let Live::Split { sizes, .. } = &mut items[0] else {
            panic!("row")
        };
        sizes
    } else {
        sizes
    };
    row[0] = Some(420.);
    local.capture(named_pixels(&live));
    let mut live = local.layout.clone();
    let installed = live.center.clone();
    if nested {
        let Live::Split { sizes, .. } = &mut live.center else {
            panic!("split")
        };
        sizes[1] = Some(310.);
    } else {
        live.bottom.as_mut().expect("bottom").size = 310.;
    }
    local.capture(named_pixels(&live));
    let inner = |node: Live| match node {
        Live::Split { mut items, .. } if nested => items.remove(0),
        other => other,
    };
    let expected = inner(installed);
    assert!((drawn(&expected, 1320.)[0] - 420.).abs() < 0.01);
    assert_eq!(inner(local.layout.center), expected, "nested {nested}");
}

/// Roundoff alone must never make an opened layout look edited.
#[test]
fn harmless_fraction_roundoff() {
    let tree = row(&THREE, &[Some(0.27), Some(0.66), Some(0.07)]);
    let area = [1600., 900.];
    assert_eq!(
        bridge::capture(named_pixels(&bridge::project(&tree, area)), &tree, area),
        tree
    );
}

/// A side is a user-sized neighbour of the centre, even below chart comfort.
#[test]
fn both_sides_survive_release_and_restart() {
    for left in [true, false] {
        for width in [1094., 1600.] {
            let host = [width, 900.];
            let mut tree = PresetTopology {
                engine: Some(DockEngine::Editor),
                center: panel("ChartTabs"),
                ..Default::default()
            };
            let side = if left {
                &mut tree.left
            } else {
                &mut tree.right
            };
            *side = Some((panel("Orders"), 0.25));
            let mut live = bridge::project(&tree, host);
            let side = if left {
                &mut live.left
            } else {
                &mut live.right
            };
            let released = width - 494.;
            side.as_mut().expect("side").size = released;
            let saved = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
            let restored = bridge::project(&saved, host);
            let actual = if left { restored.left } else { restored.right }
                .expect("side")
                .size;
            assert!((actual - released).abs() <= 1., "{actual} vs {released}");
        }
    }
}

/// A squeezed third wish still owns its full fraction outside the dragging window.
#[test]
fn narrow_drag_keeps_orders_on_wide_peer() {
    let tree = row(
        &["ChartTabs", "ChartTabs~copy", "Orders"],
        &[None, None, Some(0.3)],
    );
    let host = [1300., 900.];
    let mut live = bridge::project(&tree, host);
    let Live::Split { sizes, .. } = &mut live.center else {
        panic!("split")
    };
    sizes[0] = Some(620.);
    let saved = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
    let Node::Split { children, .. } = &saved.center else {
        panic!("split")
    };
    assert_eq!(children[2].1, Some(0.3));
    let peer = bridge::project(&saved, [2560., 1200.]);
    assert!((drawn(&peer.center, 2560.)[2] - 768.).abs() < 1.);
}

/// A fixed strip leaves only the remaining height for fully sized neighbours.
#[test]
fn fixed_strip_release_survives_restart() {
    let mut tree = row(
        &["DetectsStrip", "Orders", "Log"],
        &[Some(0.), Some(0.5), Some(0.5)],
    );
    let Node::Split { axis, .. } = &mut tree.center else {
        panic!("column")
    };
    *axis = Axis::Vertical;
    let host = [1600., 900.];
    let mut live = bridge::project(&tree, host);
    let Live::Split { sizes, .. } = &mut live.center else {
        panic!("column")
    };
    sizes[2] = Some(350.);
    let saved = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
    let after = drawn(&bridge::project(&saved, host).center, 900.);
    assert!(
        (after[2] - 350.).abs() < 1. && (after[0] - 26.).abs() < 1.,
        "{after:?}"
    );
}

/// Joining, leaving or moving a tab must not turn a slot or its ancestors into local pixels.
#[test]
fn surviving_strips_keep_preferences() {
    let host = [1094., 606.];
    let mut tree = row(&["ChartTabs", "Orders"], &[None, Some(0.42)]);
    let Node::Split { children, .. } = &mut tree.center else {
        panic!("outer")
    };
    let tabs = |names: &[&str], chosen: &str| Node::Tabs {
        panels: names.iter().map(|n| n.to_string()).collect(),
        active: Some(chosen.into()),
    };
    children[1].0 = Node::Split {
        axis: Axis::Vertical,
        fixed_px: Some(380.),
        children: vec![
            (tabs(&["Orders", "Log", "Report"], "Log"), Some(0.4)),
            (tabs(&["Assets", "News"], "Assets"), None),
        ],
    };
    let mut live = named_pixels(&bridge::project(&tree, host));
    let Node::Split { children, .. } = &mut live.center else {
        panic!("outer")
    };
    let Node::Split { children, .. } = &mut children[1].0 else {
        panic!("inner")
    };
    children[0].0 = tabs(&["Orders", "Log"], "Orders");
    children[1].0 = tabs(&["Report", "Assets", "News"], "Report");
    let captured = round_trip(&bridge::capture(live, &tree, host));
    let Node::Split { children, .. } = &mut tree.center else {
        panic!("outer")
    };
    let Node::Split { children, .. } = &mut children[1].0 else {
        panic!("inner")
    };
    children[0].0 = tabs(&["Orders", "Log"], "Log");
    children[1].0 = tabs(&["Report", "Assets", "News"], "Assets");
    assert_eq!(captured, tree);
}

/// A fresh selection in the first docked book beats its older preset value.
#[test]
fn live_books_style_wins() {
    use moon_core::config::BookKind;
    let mut saved = row(&["Orders", "ExchangeBooks"], &[None, Some(0.4)]);
    saved.exchange_books = Some(BookKind::Bars);
    let mut live = named_pixels(&bridge::project(&saved, [1200., 900.]));
    live.exchange_books = Some(BookKind::Ladder);
    assert_eq!(
        bridge::capture(live, &saved, [1200., 900.]).exchange_books,
        Some(BookKind::Ladder)
    );
}

/// Neither a light touch nor a fresh drop at MoonUI's floor stretches a natural strip.
#[test]
fn natural_strip_is_fixed_at_the_floor() {
    let mut tree = row(&["Orders", "DetectsStrip"], &[None, None]);
    let Node::Split { axis, .. } = &mut tree.center else {
        panic!("row")
    };
    *axis = Axis::Vertical;
    let host = [1200., 900.];
    let mut live = named_pixels(&bridge::project(&tree, host));
    let Node::Split { children, .. } = &mut live.center else {
        panic!("row")
    };
    children[1].1 = Some(112.);
    assert_eq!(bridge::capture(live.clone(), &tree, host), tree);
    tree.center = panel("Orders");
    let dropped = bridge::capture(live, &tree, host);
    let Live::Split { sizes, .. } = bridge::project(&dropped, host).center else {
        panic!("row")
    };
    assert_eq!(sizes[1], Some(26.));
}

/// Read the rendered lengths independently of the allocator, including implicit flex.
fn drawn(node: &Live, extent: f32) -> Vec<f32> {
    let Live::Split { sizes, .. } = node else {
        panic!("split")
    };
    let mut result = sizes.clone();
    if result.iter().all(Option::is_some) {
        result[0] = None;
    }
    let rest = extent - 6. * (sizes.len() - 1) as f32 - result.iter().flatten().sum::<f32>();
    result
        .into_iter()
        .map(|size| size.unwrap_or(rest))
        .collect()
}

/// Save As must accept the captured layout, and opening it must reproduce the release.
fn round_trip(tree: &PresetTopology) -> PresetTopology {
    let value = serde_json::json!(tree);
    codec("manual_dock")
        .expect("codec")
        .validate(&value, PresetMode::Manual)
        .expect("valid dock");
    serde_json::from_value(value).expect("readable preset")
}

/// Check the native write against independently calculated post-drag edges.
fn drag(
    tree: &PresetTopology,
    width: f32,
    index: usize,
    px: f32,
    expected: &[f32],
) -> PresetTopology {
    let host = [width, 900.];
    let mut live = bridge::project(tree, host);
    assert_eq!(bridge::capture(named_pixels(&live), tree, host), *tree);
    let Live::Split { sizes, .. } = &mut live.center else {
        panic!("split")
    };
    sizes[index] = Some(px);
    let saved = round_trip(&bridge::capture(named_pixels(&live), tree, host));
    let after = drawn(&bridge::project(&saved, host).center, width);
    println!("release {expected:?} refit {after:?}");
    assert!(
        after.iter().zip(expected).all(|(a, b)| (a - b).abs() <= 1.),
        "{after:?} vs {expected:?}: {saved:?}"
    );
    let Node::Split { children, .. } = &saved.center else {
        panic!("split")
    };
    let sum = children.iter().filter_map(|(_, s)| *s).sum::<f32>();
    assert!(sum <= 1.000001);
    if let Node::Split { children: old, .. } = &tree.center {
        if old.iter().all(|(_, s)| s.is_some()) {
            assert!(children.iter().all(|(_, s)| s.is_some()) && (sum - 1.).abs() < 0.000001);
        } else {
            assert!(children.iter().any(|(_, s)| s.is_none()));
        }
    }
    saved
}

/// A single basis edit must neither overflow the codec nor leave spare pixels to redistribute.
#[test]
fn full_fractions_follow_both_directions() {
    let tree = row(&["Orders", "Log"], &[Some(0.5), Some(0.5)]);
    for last in [300., 700.] {
        drag(&tree, 1000., 1, last, &[994. - last, last]);
    }
}

/// A chart explicitly shrunk below comfort must keep the released edge.
#[test]
fn chart_concessions_survive_refitting() {
    let tree = row(&["ChartTabs", "ChartTabs~copy"], &[Some(0.3), Some(0.7)]);
    for last in [800., 1200.] {
        drag(&tree, 1600., 1, last, &[1594. - last, last]);
    }
}

const THREE: [&str; 3] = ["ChartTabs", "Orders", "ExchangeBooks"];

/// Only the adjacent slot pays until it hits its minimum.
#[test]
fn chart_and_neighbour_exchange_space() {
    for (f, width, middle) in [(0.25, 888., 300.), (0.2, 800., 468.)] {
        let tree = row(&THREE, &[None, Some(f), Some(f)]);
        let saved = drag(&tree, 1600., 0, width, &[width, middle, 1600. * f]);
        let Node::Split { children, .. } = saved.center else {
            panic!("split")
        };
        assert_eq!(children[2].1, Some(f));
    }
}

/// Once Orders has no spare space, the chart must pay for a wider book.
#[test]
fn push_past_a_minimum() {
    drag(
        &row(&THREE, &[None; 3]),
        1094.,
        2,
        400.,
        &[462., 220., 400.],
    );
}

/// The second drag must not undo the first or pin an untouched slot.
#[test]
fn successive_drags_keep_the_far_edge() {
    let tree = row(&["Orders", "Log", "Assets"], &[None; 3]);
    let third = 1588. / 3.;
    let saved = drag(&tree, 1600., 0, 600., &[600., 988. - third, third]);
    drag(&saved, 1600., 2, 460., &[600., 528., 460.]);
}

/// A pointer past the adjacent slot must push onward in both directions and
/// stop where the remaining slots all reach their minima.
#[test]
fn push_stops_at_minimums() {
    let tree = row(&["Orders", "Assets", "Log"], &[None; 3]);
    drag(&tree, 1400., 0, 1200., &[948., 220., 220.]);
    drag(&tree, 1400., 2, 1200., &[220., 220., 948.]);
    let charts = row(&["ChartTabs", "ChartTabs~copy"], &[None; 2]);
    drag(&charts, 1000., 1, 400., &[594., 400.]);
}

/// The middle handle of a four-slot split writes the whole prefix in MoonUI.
#[test]
fn inner_handle_is_relative_to_the_neighbours() {
    let tree = row(&["Orders", "Assets", "Log", "News"], &[None; 4]);
    drag(&tree, 1618., 1, 856., &[400., 450., 350., 400.]);
}

/// Repeated edits inside random rows and columns exercise local denominators and codec limits.
#[test]
fn nested_drag_sequences_round_trip() {
    let mut seed = 9847_u32;
    let mut next = |limit: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % limit
    };
    for _ in 0..120 {
        let vertical = next(2) == 0;
        let width = 1000. + next(1800) as f32;
        let host = if vertical {
            [1400., width]
        } else {
            [width, 900.]
        };
        let count = 2 + next(2) as usize;
        let mut tree = row(&["Orders", "Assets", "Log"][..count], &[None; 3]);
        let Node::Split { axis, children, .. } = &mut tree.center else {
            panic!("split")
        };
        if vertical {
            *axis = Axis::Vertical;
        }
        if next(2) == 0 {
            for (_, f) in children.iter_mut() {
                *f = Some(1. / count as f32);
            }
        }
        let nested = Node::Split {
            axis: if vertical {
                Axis::Horizontal
            } else {
                Axis::Vertical
            },
            children: vec![(panel("News"), None), (panel("Report"), Some(0.35))],
            fixed_px: None,
        };
        children[next(count as u32) as usize].0 = nested;
        // A parent whose axis is perpendicular leaves the entire test length to the inner split.
        tree.center = Node::Split {
            axis: if vertical {
                Axis::Horizontal
            } else {
                Axis::Vertical
            },
            children: vec![(tree.center, None), (panel("CoreStatus"), Some(0.25))],
            fixed_px: None,
        };
        for _ in 0..6 {
            let mut live = bridge::project(&tree, host);
            assert_eq!(bridge::capture(named_pixels(&live), &tree, host), tree);
            let Live::Split { items, .. } = &mut live.center else {
                panic!("parent")
            };
            let mut expected = drawn(&items[0], width);
            let i = if next(2) == 0 { 0 } else { count - 1 };
            let neighbour = if i == 0 { 1 } else { i - 1 };
            let floor = if vertical { 112. } else { 220. };
            let pool = expected[i] + expected[neighbour];
            let end = floor + (pool - 2. * floor) * (next(101) as f32 / 100.);
            if (end - expected[i]).abs() <= 0.5 {
                continue;
            }
            expected[i] = end;
            expected[neighbour] = pool - end;
            let Live::Split { sizes, .. } = &mut items[0] else {
                panic!("inner")
            };
            sizes[i] = Some(end);
            tree = round_trip(&bridge::capture(named_pixels(&live), &tree, host));
            let Live::Split { items, .. } = bridge::project(&tree, host).center else {
                panic!("parent")
            };
            let actual = drawn(&items[0], width);
            assert!(
                actual
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| (a - b).abs() <= 1.),
                "{actual:?} vs {expected:?} {tree:?}"
            );
        }
    }
}

/// Both handles must actually move when held, and the painted slots must survive release.
#[gpui::test]
fn real_row_and_column(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let names = ["Orders", "Log", "Assets"];
    for vertical in [false, true] {
        let mut tree = row(&names, &[None; 3]);
        if vertical && let Node::Split { axis, .. } = &mut tree.center {
            *axis = Axis::Vertical;
        }
        let host = [1600., 900.];
        let mut stage = Stage::open(cx, &tree, host);
        let lengths = |stage: &mut Stage| {
            names.map(|name| {
                let b = stage.visual.debug_bounds(name).expect(name);
                f32::from(if vertical {
                    b.size.height
                } else {
                    b.size.width
                })
            })
        };
        for i in [0, 1] {
            let before = lengths(&mut stage);
            let b = stage.visual.debug_bounds(names[i]).expect("slot");
            let (start, end) = if vertical {
                let p = point(b.center().x, b.bottom() + px(4.));
                (p, p + point(px(0.), px(35.)))
            } else {
                let p = point(b.right() + px(4.), b.center().y);
                (p, p + point(px(35.), px(0.)))
            };
            let (button, keys) = (MouseButton::Left, Modifiers::none());
            stage.visual.simulate_mouse_down(start, button, keys);
            stage.visual.simulate_frame();
            stage.visual.simulate_mouse_move(end, button, keys);
            stage.visual.simulate_frame();
            stage.visual.simulate_mouse_up(end, button, keys);
            stage.visual.simulate_frame();
            let released = lengths(&mut stage);
            assert!(released[i] > before[i] + 25., "{before:?} -> {released:?}");
            assert!((released[2 - 2 * i] - before[2 - 2 * i]).abs() <= 1.);
            tree = round_trip(&bridge::capture(
                named_pixels(&stage.topology()),
                &tree,
                host,
            ));
            stage.install(&tree);
            let after = lengths(&mut stage);
            assert!(
                after.iter().zip(released).all(|(a, b)| (a - b).abs() <= 1.),
                "{after:?} vs {released:?}"
            );
        }
    }
}
