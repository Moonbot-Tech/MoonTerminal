//! Seeded sequences checking allocation, codec acceptance and journal reversibility.

use super::*;

/// A repeatable source of gestures with no process-global state.
struct Stream(u32);

impl Stream {
    /// Use the high bits to avoid low-bit cycles in the small choices below.
    fn pick(&mut self, len: usize) -> usize {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as usize % len
    }

    /// Every generated edit addresses the currently displayed tree.
    fn op(&mut self, draft: &Draft, area: Area) -> EditOp {
        let names = fold::names(&draft.view().dock.center);
        let kind = K::ALL[self.pick(K::ALL.len())];
        if names.is_empty() {
            return EditOp::Add(kind);
        }
        let name = names[self.pick(names.len())].clone();
        let slots = draft.slots(area);
        let slot = &slots[self.pick(slots.len())];
        let side = [Side::Left, Side::Right, Side::Top, Side::Bottom][self.pick(4)];
        match self.pick(10) {
            0 | 1 => EditOp::Remove(name),
            2 => EditOp::Duplicate(name),
            3 => EditOp::Add(kind),
            4 => EditOp::Place {
                source: Source::New(kind),
                target: Target::Window { side },
            },
            5 => EditOp::Place {
                source: Source::Existing(name),
                target: Target::Tab {
                    strip: names[self.pick(names.len())].clone(),
                    index: self.pick(4),
                },
            },
            6 => EditOp::Place {
                source: Source::Existing(name),
                target: Target::Edge {
                    path: slot.path.clone(),
                    side,
                },
            },
            7 => EditOp::Place {
                source: Source::New(kind),
                target: Target::Edge {
                    path: slot.path.clone(),
                    side,
                },
            },
            8 => {
                let handles = draft.dividers(area);
                if handles.is_empty() {
                    return EditOp::Add(kind);
                }
                let h = &handles[self.pick(handles.len())];
                EditOp::Resize {
                    path: h.path.clone(),
                    divider: h.index,
                    to: self.pick(1700) as f32,
                }
            }
            _ => EditOp::SetBlock {
                name,
                entry: Box::new(BlockEntry {
                    header: Some(self.pick(2) == 0),
                    ..Default::default()
                }),
            },
        }
    }
}

/// A duplicated name, a compressed neighbour or a lossy journal snapshot breaks the sequence.
#[test]
fn thousands_of_edits_round_trip() {
    let mut random = Stream(471);
    let mut accepted = 0;
    for _ in 0..64 {
        let mut draft = one("ChartTabs");
        for _ in 0..48 {
            let op = random.op(&draft, AREA);
            let before = draft.view().dock.center.clone();
            let floor = crate::config::presets::allocate::minimum(&before, AREA.gap);
            let previously_fit = floor[0] <= AREA.size[0] && floor[1] <= AREA.size[1];
            let preview = draft.preview(&op, AREA);
            let resize = matches!(op, EditOp::Resize { .. });
            let moving = matches!(
                op,
                EditOp::Place {
                    source: Source::Existing(_),
                    ..
                }
            );
            let tab = preview.as_ref().is_ok_and(|landing| landing.tab.is_some());
            let result = draft.apply(op, AREA);
            assert_eq!(preview, result);
            if result.is_err() {
                continue;
            }
            accepted += 1;
            let stored: Sections =
                serde_json::from_slice(&serde_json::to_vec(&draft.snapshot()).unwrap()).unwrap();
            for (key, value) in &stored {
                if let Some(c) = codec(key) {
                    c.validate(value, PresetMode::Manual).unwrap();
                }
            }
            let reopened = EditView::read(PresetMode::Manual, &stored).unwrap();
            assert_eq!(&reopened, draft.view());
            if !resize {
                unchanged_splits(
                    &before,
                    &reopened.dock.center,
                    moving.then(|| result.as_ref().unwrap().name.as_str()),
                );
            }
            let mut seen = BTreeSet::new();
            let floor = crate::config::presets::allocate::minimum(&reopened.dock.center, AREA.gap);
            let fits = floor[0] <= AREA.size[0] && floor[1] <= AREA.size[1];
            assert!(
                fits || tab || !previously_fit,
                "only a tab may newly compress an otherwise legal workspace"
            );
            for slot in allocate(&reopened.dock.center, AREA.size, AREA.gap) {
                let node = fold::at(&reopened.dock.center, &slot.path).unwrap();
                if matches!(node, Node::Split { .. }) {
                    continue;
                }
                for name in fold::names(node) {
                    let min = need(kind_of(&name).unwrap()).min;
                    assert!(
                        !fits || (slot.rect[2] + 0.01 >= min[0] && slot.rect[3] + 0.01 >= min[1]),
                        "{name} {slot:?}"
                    );
                    assert!(seen.insert(name));
                }
            }
            assert_eq!(seen.len(), reopened.dock.panel_names().len());
        }
        let end = serde_json::to_vec(&draft.snapshot()).unwrap();
        while draft.undo() {}
        assert_eq!(draft.snapshot(), *draft.start());
        while draft.redo() {}
        assert_eq!(serde_json::to_vec(&draft.snapshot()).unwrap(), end);
    }
    assert!(accepted >= 1500, "only {accepted} actual edits");
}

/// Exercise every divider, including nested and squeezed rows, across continued drags.
/// Only slots changing length can change their wishes. Hidden slots keep their reservation.
#[test]
fn every_divider_spares_untouched_wishes() {
    let mut random = Stream(921);
    let mut moved = 0;
    for width in [820., 1094., 1600.25, 1920., 2560.] {
        for mode in [PresetMode::Manual, PresetMode::Auto] {
            let area = Area {
                size: [width, 900.],
                ..AREA
            };
            let mut start = regression::columns(&[
                ("Orders", Some(350.), Some(0.)),
                ("ChartTabs", None, None),
                ("Assets", None, Some(0.18)),
                ("Log", None, Some(0.2)),
                ("Coins", None, Some(0.1)),
            ]);
            let mut dock = start.remove("manual_dock").unwrap();
            dock["center"]["children"][2][0] = json!({"kind":"split","axis":"vertical","children":[[{"kind":"panel","name":"Assets"},null],[{"kind":"panel","name":"News"},0.35]]});
            start.insert(view::keys(mode).0.into(), dock);
            start.insert(
                "blocks".into(),
                json!({"entries":{"Log":{"label":"local"}}}),
            );
            let mut d = open(mode, start.clone(), &["Coins".into()]).unwrap();
            for handle in d.dividers(area) {
                let initial = d.slots(area);
                let before = d.view().dock.center.clone();
                let axis = usize::from(handle.axis == Axis::Vertical);
                let edge = handle.rect[axis];
                d.begin_resize(handle.path.clone(), handle.index).unwrap();
                for _ in 0..8 {
                    let to = edge + random.pick(701) as f32 - 350.;
                    let result = d.continue_resize(handle.path.clone(), handle.index, to, area);
                    if !handle.movable() {
                        assert!(result.is_err());
                    }
                    if result.is_ok() {
                        moved += 1;
                    }
                    let current = d.slots(area);
                    let actual = d
                        .dividers(area)
                        .into_iter()
                        .find(|h| h.path == handle.path && h.index == handle.index)
                        .unwrap();
                    let expected = to.clamp(handle.limits[0], handle.limits[1]);
                    assert!(
                        (actual.rect[axis] - expected).abs() <= 0.501,
                        "{area:?} {handle:?}, requested {to}, got {actual:?} ({result:?})"
                    );
                    for (a, b) in initial.iter().zip(&current) {
                        let Some((&idx, parent)) = a.path.split_last() else {
                            continue;
                        };
                        let Node::Split { children: old, .. } = fold::at(&before, parent).unwrap()
                        else {
                            unreachable!()
                        };
                        let Node::Split { children: new, .. } =
                            fold::at(&d.view().dock.center, parent).unwrap()
                        else {
                            unreachable!()
                        };
                        if parent != handle.path
                            || (a.rect[axis + 2] - b.rect[axis + 2]).abs() <= 0.5
                        {
                            let i = idx as usize;
                            assert_eq!(old[i].1, new[i].1, "{width} {handle:?} {a:?} {b:?}");
                            assert_eq!(
                                crate::config::presets::slots::fixed_px(&old[i].0),
                                crate::config::presets::slots::fixed_px(&new[i].0)
                            );
                        }
                    }
                    assert_eq!(
                        d.view().blocks.entries["Log"].label.as_deref(),
                        Some("local")
                    );
                    assert!(d.view().dock.valid_fractions());
                }
                d.end_resize().unwrap();
                if d.can_undo() {
                    assert!(d.undo());
                }
                assert_eq!(d.snapshot(), start);
            }
        }
    }
    assert!(moved >= 100, "{moved} accepted samples");
}

/// A placement may divide its target or collapse an emptied ancestor, never
/// rewrite a surviving split with the same direct members in the same order.
fn unchanged_splits(before: &Node, after: &Node, moving: Option<&str>) {
    let Node::Split { children, axis, .. } = before else {
        return;
    };
    let names = fold::names(before);
    let at = fold::enclosing(after, &names);
    if let Some(Node::Split {
        children: next,
        axis: other,
        ..
    }) = fold::at(after, &at)
    {
        if !moving.is_some_and(|p| fold::contains(before, p))
            && axis == other
            && children.len() == next.len()
            && children
                .iter()
                .zip(next)
                .all(|((left, _), (right, _))| fold::names(left) == fold::names(right))
        {
            for ((left, f), (right, g)) in children.iter().zip(next) {
                assert_eq!(f, g);
                assert_eq!(
                    crate::config::presets::slots::fixed_px(left),
                    crate::config::presets::slots::fixed_px(right)
                );
            }
        }
    }
    for (child, _) in children {
        unchanged_splits(child, after, moving);
    }
}

/// Random edge and middle placements exercise fixed slots, hidden neighbours
/// and window-local entries together, also below the total hard minimum.
#[test]
fn placements_at_multiple_widths() {
    let mut random = Stream(98);
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        for width in [450., 1094., 1600.25, 2560.] {
            let area = Area {
                size: [width, 900.],
                ..AREA
            };
            let mut input = regression::columns(&[
                ("Coins", Some(340.), Some(0.)),
                ("ChartTabs", None, None),
                ("Assets", None, Some(0.1)),
                ("Log", None, Some(0.2)),
            ]);
            let dock = input.remove("manual_dock").unwrap();
            input.insert(view::keys(mode).0.into(), dock);
            input.insert(
                "blocks".into(),
                json!({"entries":{"Log":{"label":"local"}}}),
            );
            let detached = ["Assets".into()];
            let mut accepted = 0;
            for _ in 0..6 {
                let mut d = open(mode, input.clone(), &detached).unwrap();
                for _ in 0..12 {
                    let choice = random.op(&d, area);
                    let op = match choice {
                        EditOp::Place { .. } | EditOp::Add(_) | EditOp::Duplicate(_) => choice,
                        _ => EditOp::Add(K::ALL[random.pick(K::ALL.len())]),
                    };
                    let moving = matches!(
                        op,
                        EditOp::Place {
                            source: Source::Existing(_),
                            ..
                        }
                    );
                    let before = d.view().dock.center.clone();
                    let preview = d.preview(&op, area);
                    let result = d.apply(op, area);
                    assert_eq!(preview, result);
                    let Ok(landed) = result else { continue };
                    accepted += 1;
                    let root = &d.view().dock.center;
                    unchanged_splits(&before, root, moving.then_some(landed.name.as_str()));
                    let path = fold::enclosing(root, std::slice::from_ref(&landed.name));
                    assert_eq!(
                        landed.rect,
                        d.slots(area).iter().find(|s| s.path == path).unwrap().rect
                    );
                    assert_eq!(
                        d.view().blocks.entries["Log"].label.as_deref(),
                        Some("local")
                    );
                    assert!(!fold::contains(root, "Assets"));
                    let full = EditView::read(mode, &d.snapshot()).unwrap();
                    assert!(fold::contains(&full.dock.center, "Assets"));
                    assert!(full.dock.valid_fractions());
                }
                let end = d.snapshot();
                while d.undo() {}
                assert_eq!(d.snapshot(), input);
                while d.redo() {}
                assert_eq!(d.snapshot(), end);
            }
            assert!(accepted >= 30, "{mode:?} {width} {accepted}");
        }
    }
}
