//! Desktop changes are compared with the visible end state, including interrupted publications.

use super::*;
use crate::config::presets::{
    DockEngine, PresetNode, PresetState, PresetTopology, sections::windows::FORMAT,
};
use serde_json::json;

mod review;

/// A copied definition keeps its ids but does not confer access to a different preset's slots.
#[test]
fn closing_a_copy_does_not_return_into_the_original_preset() {
    let source = ordinary();
    let set = section(&source.open[..1]);
    let original = PresetId::from("user.home");
    let copy = PresetId::from("user.copy");
    let dock = &source.open[0].window.dock;
    let a = WindowTarget {
        preset: &original,
        windows: &set,
        owner: true,
        entered: 1,
    };
    let b = WindowTarget {
        preset: &copy,
        entered: 2,
        ..a
    };
    let live = source.switch(dock, None, Some(a)).next;
    let mut copied = live.switch(dock, Some(a), Some(b)).next;
    let id = source.open[0].window.id;
    assert_eq!(copied.close(id, Some((&original, dock))), None);
    assert_eq!(copied.closed.get(&id), Some(&WindowClose::Closed));
    let back = copied.switch(dock, Some(b), Some(a)).next;
    assert_eq!(back.open[0].slot, source.open[0].slot);
}

/// Delete undo must bring back both the lender and the user's actual dock for a local panel.
/// Exercise an inactive selection and the last snapshot taken on a delayed owner departure.
#[test]
fn undo_restores_chart_origins_and_panel_homes() {
    for active in [true, false] {
        let mode = PresetMode::Manual;
        let mut state = PresetState::default();
        let original = PresetId::from("user.home");
        let restored = PresetId::from("user.restored");
        let before = ordinary();
        let set = section(&before.open);
        let owner = WindowTarget {
            preset: &original,
            windows: &set,
            owner: true,
            entered: 1,
        };
        let dock = before.open[0].window.dock.clone();
        let origin = NativeWindow {
            rect: before.open[1].window.rect,
            chart: Some(ChartOrigin {
                host: "ChartTabs".into(),
                num: 3,
                bucket: crate::config::ChartBucket::Shared,
            }),
        };
        let chart = before.open[1].window.id;
        let panel = before.open[0].window.id;
        let mut session = before.switch(&dock, None, Some(owner)).next;
        session.origins.insert(chart, origin.clone());
        session.homes.insert(panel, dock.clone());
        if !active {
            session = session.switch(&dock, Some(owner), None).next;
        }
        *local_session(state.group_mut("A"), mode) = Some(session);
        let removed = RemovedWindows::take(&mut state, mode, &original);
        if active {
            let session = local_session(state.group_mut("A"), mode);
            *session = Some(
                session
                    .as_ref()
                    .unwrap()
                    .switch(&dock, Some(owner), None)
                    .next,
            );
        }
        assert!(
            !String::from_utf8(state.journal_bytes().unwrap())
                .unwrap()
                .contains(&original.0)
        );
        removed.restore(&mut state, mode, &original, &restored);
        let returned = local_session(state.group_mut("A"), mode)
            .as_ref()
            .unwrap()
            .switch(
                &dock,
                None,
                Some(WindowTarget {
                    preset: &restored,
                    ..owner
                }),
            )
            .next;
        assert_eq!(returned.origins.get(&chart), Some(&origin));
        assert_eq!(returned.homes.get(&panel), Some(&dock));
        assert_eq!(returned.open[0].slot.as_ref().unwrap().preset, restored);
    }
}

/// A detachment made in P is docked in Q and needs its original address on return to P.
#[test]
fn inactive_chart_addresses_survive_the_journal_until_return() {
    let before = ordinary();
    let target = section(&before.open[1..]);
    let mut image = transition(&before, None, Some(&target)).next;
    let chart = image.open[0].window.id;
    let origin = NativeWindow {
        rect: image.open[0].window.rect,
        chart: Some(ChartOrigin {
            host: "ChartTabs~copy".into(),
            num: 7,
            bucket: crate::config::ChartBucket::Shared,
        }),
    };
    image.origins.insert(chart, origin.clone());
    let plain = transition(&image, Some(&target), None).next;
    let saved = read_live(json!(plain)).unwrap().unwrap();
    assert!(!saved.open.iter().any(|w| w.window.id == chart));
    let mut returned = transition(&saved, None, Some(&target)).next;
    assert_eq!(returned.origins.get(&chart), Some(&origin));
    returned.close(chart, None);
    let left = transition(&returned, Some(&target), None).next;
    assert!(!left.origins.contains_key(&chart));
}

/// The legacy source includes an absolute restore rectangle and a chart address. Adoption
/// consumes one identity even when two windows have the same size and monitor.
#[test]
fn native_return_addresses_follow_only_the_first_desktop() {
    let mut before = ordinary();
    let raw = GeomRect {
        x: -1450,
        fullscreen: true,
        ..before.open[0].window.rect
    };
    let panel = before.open[0].window.id;
    let chart = before.open[1].window.id;
    before.origins.insert(
        panel,
        NativeWindow {
            rect: raw,
            chart: None,
        },
    );
    before.origins.insert(
        chart,
        NativeWindow {
            rect: raw,
            chart: Some(ChartOrigin {
                host: "ChartTabs~copy".into(),
                num: 7,
                bucket: crate::config::ChartBucket::Core(2),
            }),
        },
    );
    let take = section(&before.open[..1]);
    let after = transition(&before, None, Some(&take)).next;
    assert_eq!(after.origins.len(), 1);
    assert_eq!(after.origins.get(&chart), before.origins.get(&chart));
    let mut wire = json!(after);
    wire["origins"][panel.to_string()] = json!(before.origins[&panel]);
    let restored = read_live(wire).unwrap().unwrap();
    assert_eq!(after, restored);
    let last = transition(&restored, Some(&take), None).next;
    assert_eq!(last.origins[&chart].rect, raw);
    assert_eq!(last.open.len(), 1);
    assert_eq!(last.open[0].window.id, chart);
}

/// A moved chart returns to a strip on close. It cannot also reopen as a native window.
#[test]
fn adopted_chart_address_survives_restart_until_close() {
    let mut before = ordinary();
    let chart = before.open[1].window.id;
    let address = ChartOrigin {
        host: "ChartTabs~copy".into(),
        num: 7,
        bucket: crate::config::ChartBucket::Core(2),
    };
    before.origins.insert(
        chart,
        NativeWindow {
            rect: before.open[1].window.rect,
            chart: Some(address.clone()),
        },
    );
    let target = section(&before.open[1..]);
    let image = transition(&before, None, Some(&target)).next;
    let mut restored = read_live(json!(image)).unwrap().unwrap();
    assert_eq!(restored.origins[&chart].chart.as_ref(), Some(&address));
    assert_eq!(restored.kept_windows.as_ref().unwrap(), &before.open[..1]);
    restored.close(chart, None);
    assert!(restored.origins.is_empty());
    let last = transition(&restored, Some(&target), None).next;
    assert_eq!(&last.open, &before.open[..1]);
}

/// A stable window id is independent of panel, position and terminal identity.
fn host(n: u128, panel: &str) -> OpenWindow {
    OpenWindow {
        window: PresetWindow {
            id: Uuid::from_u128(n),
            name: Some(panel.into()),
            enabled: true,
            rect: GeomRect {
                x: n as i32 * 10,
                y: 30,
                w: 600,
                h: 400,
                maximized: false,
                fullscreen: false,
                display_uuid: Some(Uuid::from_u128(700)),
            },
            dock: PresetTopology {
                engine: Some(DockEngine::Editor),
                center: PresetNode::Panel {
                    name: panel.into(),
                    fixed_px: None,
                    bare: false,
                },
                ..Default::default()
            },
        },
        slot: None,
    }
}

/// A managed list can explicitly request no windows.
fn section(items: &[OpenWindow]) -> WindowsSection {
    WindowsSection {
        main: None,
        windows: items.iter().map(|o| o.window.clone()).collect(),
    }
}

/// An unmanaged desktop is independent of which ordinary preset is selected.
fn ordinary() -> WindowSession {
    let mut orders = host(1, "Orders");
    orders.slot = Some(PanelSlot {
        preset: PresetId::from("user.home"),
        panel: "Orders".into(),
    });
    WindowSession {
        open: vec![orders, host(2, "ChartTabs")],
        ..Default::default()
    }
}

/// Consecutive selections of these single-set fixtures have one owner and a stable preset id.
fn transition(
    session: &WindowSession,
    old: Option<&WindowsSection>,
    new: Option<&WindowsSection>,
) -> WindowSwitch {
    let identity = |set: &WindowsSection| {
        PresetId(format!(
            "user.{}",
            set.windows.first().map_or(0, |w| w.id.as_u128())
        ))
    };
    let from = old.map(identity);
    let to = new.map(identity);
    session.switch(
        &PresetTopology::default(),
        old.zip(from.as_ref())
            .map(|(windows, preset)| WindowTarget {
                preset,
                windows,
                owner: true,
                entered: 1,
            }),
        new.zip(to.as_ref()).map(|(windows, preset)| WindowTarget {
            preset,
            windows,
            owner: true,
            entered: 2,
        }),
    )
}

/// Apply only the returned actions, so a missing close, open or move fails independently of next.
fn perform(mut open: Vec<OpenWindow>, actions: &WindowActions) -> Vec<OpenWindow> {
    open.retain(|w| !actions.close.contains(&w.window.id));
    for (id, rect) in &actions.moves {
        open.iter_mut()
            .find(|w| w.window.id == *id)
            .expect("live host")
            .window
            .rect = *rect;
    }
    for update in &actions.update {
        let current = open
            .iter_mut()
            .find(|w| w.window.id == update.window.id)
            .expect("live host");
        assert_eq!(current.window.rect, update.window.rect);
        current.clone_from(update);
    }
    open.extend(actions.open.clone());
    open.sort_by_key(|w| w.window.id);
    open
}

/// Replacing the first kept set on the second or third switch would lose both old windows.
#[test]
fn three_windowed_presets_and_an_empty_set_restore_the_first_desktop() {
    let start = ordinary();
    let a = section(&[host(3, "News")]);
    let b = section(&[host(4, "Report")]);
    let c = section(&[host(5, "Assets")]);
    let empty = section(&[]);
    let mut session = start.clone();
    for (old, new, expected) in [
        (None, None, start.open.clone()),
        (None, Some(&a), vec![host(3, "News")]),
        (Some(&a), Some(&b), vec![host(4, "Report")]),
        (Some(&b), Some(&c), vec![host(5, "Assets")]),
        (Some(&c), Some(&empty), vec![]),
        (Some(&empty), None, start.open.clone()),
        (None, None, start.open.clone()),
    ] {
        let plan = transition(&session, old, new);
        assert_eq!(perform(session.open.clone(), &plan.actions), expected);
        if old.is_none() && new.is_none() {
            assert_eq!(plan.actions, WindowActions::default());
        }
        assert_eq!(plan.next.open, expected);
        assert_eq!(plan.next.kept_windows.as_ref(), new.map(|_| &start.open));
        assert_eq!(plan.remember.as_ref().map(|saved| &saved.windows), old);
        session = plan.next;
    }
    assert_eq!(session.open, start.open);
    assert!(session.claim.is_none());
    assert_eq!(session.remembered.len(), 3);
}

/// Captured windows leave the kept set by identity. Reusing the same panel kind alone is insufficient.
#[test]
fn taken_windows_leave_the_first_set_and_disabled_windows_stay_closed() {
    let start = ordinary();
    let mut first = start
        .capture(&PresetTopology::default(), None)
        .unwrap()
        .windows;
    assert_eq!(first, section(&start.open));
    first.windows[1].enabled = false;
    let taken = transition(&start, None, Some(&first));
    assert_eq!(taken.actions.close, [Uuid::from_u128(2)]);
    assert!(taken.actions.open.is_empty());
    assert_eq!(taken.next.kept_windows, Some(vec![]));
    assert_eq!(taken.next.open, [start.open[0].clone()]);
    let other = section(&[host(3, "News")]);
    let next = transition(&taken.next, Some(&first), Some(&other));
    assert_eq!(
        next.remember.as_ref().map(|saved| &saved.windows),
        Some(&first)
    );
    assert!(
        transition(&next.next, Some(&other), None)
            .next
            .open
            .is_empty()
    );

    let same_kind = section(&[host(8, "Orders")]);
    let switched = transition(&start, None, Some(&same_kind));
    assert_eq!(switched.next.kept_windows, Some(start.open.clone()));
    let later = section(&[start.open[0].clone()]);
    let joined = transition(&switched.next, Some(&same_kind), Some(&later));
    assert_eq!(joined.next.kept_windows, Some(vec![start.open[1].clone()]));
    assert_eq!(joined.next.open, [start.open[0].clone()]);
    assert_eq!(
        transition(&joined.next, Some(&later), None).next.open,
        [start.open[1].clone()]
    );
}

/// Movement alone must preserve the live host. Replacing a dock under the same id must rebuild it.
#[test]
fn moves_closes_and_new_detachments_belong_to_the_departing_owner() {
    let original = section(&[host(1, "Orders"), host(2, "Assets")]);
    let mut changed = host(1, "Orders");
    changed.window.rect.x = 345;
    changed.window.rect.display_uuid = Some(Uuid::from_u128(45));
    let detached = host(6, "Report");
    let mut session = WindowSession {
        open: vec![changed.clone(), host(2, "Assets"), detached.clone()],
        kept_windows: Some(vec![]),
        ..Default::default()
    };
    session.close(Uuid::from_u128(2), None);
    let reset = transition(&session, Some(&original), Some(&original));
    assert_eq!(reset.actions.close, [detached.window.id]);
    assert_eq!(reset.actions.open, [host(2, "Assets")]);
    assert_eq!(
        reset.actions.moves,
        [(changed.window.id, host(1, "Orders").window.rect)]
    );
    let memory = reset.remember.unwrap().windows;
    assert_eq!(memory.windows[0], changed.window);
    assert!(!memory.windows[1].enabled);
    assert_eq!(memory.windows[2], detached.window);
    let replacement = section(&[host(1, "Log")]);
    let rebuilt = transition(&reset.next, Some(&original), Some(&replacement));
    assert_eq!(
        rebuilt.actions.close,
        [Uuid::from_u128(1), Uuid::from_u128(2)]
    );
    assert_eq!(rebuilt.actions.open, [host(1, "Log")]);
}

/// An ordinary detached panel returns to its own surviving slot, never to a new preset or a new tab.
#[test]
fn deleted_or_changed_home_does_not_get_a_panel_back() {
    let current = ordinary();
    let source = &current.open[0];
    let id = PresetId::from("user.home");
    let other = PresetId::from("user.other");
    let dock = &source.window.dock;
    assert_eq!(source.return_slot(Some((&id, dock))), source.slot.as_ref());
    assert!(source.return_slot(Some((&other, dock))).is_none());
    assert!(
        source
            .return_slot(Some((&id, &PresetTopology::default())))
            .is_none()
    );
    assert!(source.return_slot(None).is_none());
    assert!(current.open[1].return_slot(Some((&id, dock))).is_none());
}

/// Every partial host publication converges to the committed image and replays as a no-op.
#[test]
fn one_journal_image_repairs_both_sides_of_an_interrupted_switch() {
    let root = ordinary();
    let preset = section(&[host(3, "News"), host(4, "Report")]);
    let activated = transition(&root, None, Some(&preset)).next;
    let cleared = transition(&activated, Some(&preset), None).next;
    let partial = vec![host(1, "Orders"), host(4, "Report")];
    for image in [&root, &activated, &cleared] {
        let mut state = PresetState::default();
        state.group_mut("A").live_manual.window_session = Some(image.clone());
        let bytes = state.journal_bytes().unwrap();
        let restored: PresetState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.format, FORMAT);
        let saved = restored.groups["A"]
            .live_manual
            .window_session
            .as_ref()
            .unwrap();
        assert_eq!(saved.kept_windows, image.kept_windows);
        let duplicate = vec![image.open[0].clone(), image.open[0].clone()];
        for observed in [
            vec![],
            duplicate,
            partial.clone(),
            activated.open.clone(),
            root.open.clone(),
        ] {
            let reconciled = perform(observed.clone(), &saved.reconcile(&observed));
            assert_eq!(reconciled, image.open);
            assert_eq!(saved.reconcile(&reconciled), WindowActions::default());
        }
    }
}

/// One damaged live record cannot discard either a good sibling or the original detached windows.
#[test]
fn a_bad_live_host_is_isolated_from_kept_windows_and_other_groups() {
    let session = ordinary();
    let input = json!({"format": FORMAT, "groups":{
        "A":{"live_auto":{"window_session":{"open":[null,host(3,"Log"),host(3,"Log")],"kept_windows":session.open}}},
        "B":{"active_manual":"user.safe"}
    }});
    let state: PresetState = serde_json::from_value(input).unwrap();
    let saved = state.groups["A"].live_auto.window_session.as_ref().unwrap();
    assert_eq!(saved.open, [host(3, "Log")]);
    assert_eq!(saved.kept_windows, Some(session.open));
    assert_eq!(state.groups["B"].active_manual.0, "user.safe");
}

/// Physical ownership follows the earliest remaining selection in all six departure orders.
/// An owner change carries the new AUTO scope and list, even when the previous group still exists.
#[test]
fn first_claimant_hands_off_in_every_departure_order() {
    let id = PresetId::from("user.one");
    let other = PresetId::from("user.two");
    let windows = [
        section(&[host(1, "Log")]),
        section(&[host(2, "Assets")]),
        section(&[]),
    ];
    let groups = ["Z", "A", "B"];
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let claim = |i: usize| WindowClaim {
                group: groups[i],
                mode,
                preset: &id,
                entered: 100 + i as u64,
                windows: &windows[i],
                scope: [Some(71), None, Some(93)][i],
            };
            let other_mode = if mode == PresetMode::Manual {
                PresetMode::Auto
            } else {
                PresetMode::Manual
            };
            let mut active = vec![
                claim(2),
                claim(0),
                claim(1),
                WindowClaim {
                    preset: &other,
                    entered: 0,
                    ..claim(0)
                },
                WindowClaim {
                    mode: other_mode,
                    entered: 1,
                    ..claim(1)
                },
            ];
            let mut previous = None;
            let mut present = [true; 3];
            for leaving in order.into_iter().map(Some).chain([None]) {
                let transition = ownership(mode, &id, previous.as_ref(), &active);
                let wanted = present.iter().position(|&here| here);
                let expected = wanted.map(claim);
                assert_eq!(transition.owner, expected.as_ref());
                assert_eq!(
                    transition.retire,
                    previous
                        .filter(|prior| Some(*prior) != expected)
                        .map(|p| p.group)
                );
                previous = expected;
                if let Some(i) = leaving {
                    present[i] = false;
                    active.retain(|c| c.entered != 100 + i as u64);
                }
            }
        }
    }
}
