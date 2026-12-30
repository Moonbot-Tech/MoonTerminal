//! Capture, recovery and handoff regressions at the boundary with the live window host.

use super::*;
use crate::config::presets::{Draft, Sections, user};

/// The captured dock must no longer own a panel reserved for return to the original definition.
#[test]
fn detached_capture_can_be_reopened_by_the_editor() {
    let source = ordinary();
    let main = source.open[0].window.dock.clone();
    let saved = source.capture(&main, None).unwrap();
    let sections = Sections::from([
        ("manual_dock".into(), json!(saved.dock)),
        ("windows".into(), json!(saved.windows)),
    ]);
    let p = user::snapshot("Taken", PresetMode::Manual, sections).unwrap();
    let d = Draft::open(p, &[], 9, Default::default(), Default::default()).unwrap();
    assert!(d.view().dock.panel_names().is_empty());
    assert_eq!(d.view().panel_names(), ["Orders", "ChartTabs"]);
}

/// A detachment made after activating a managed layout must remember its return address across A-B-A.
#[test]
fn return_slot_survives_a_preset_round_trip() {
    let mut active = ordinary();
    active.kept_windows = Some(Vec::new());
    let a = section(&active.open);
    let b = section(&[host(8, "News")]);
    let leave = transition(&active, Some(&a), Some(&b));
    let mut state = PresetState::default();
    state.group_mut("A").live_manual.window_session = Some(leave.next);
    let restored: PresetState = serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
    let away = restored.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    let back = transition(away, Some(&b), Some(&a));
    let original = &active.open[0];
    assert_eq!(back.next.open[0].slot, original.slot);
    let id = PresetId::from("user.home");
    assert_eq!(
        back.next.open[0].return_slot(Some((&id, &original.window.dock))),
        original.slot.as_ref()
    );
}

/// A missing record during recovery is not an explicit user close.
#[test]
fn damaged_open_does_not_close_the_missing_window_or_discard_the_kept_list() {
    let ordinary = ordinary();
    let expected = section(&[host(5, "Report"), host(6, "Log")]);
    for open in [json!([host(5, "Report"), null]), json!("bad")] {
        let state: PresetState = serde_json::from_value(json!({
            "format": FORMAT, "groups":{"A":{"live_manual":{"window_session":{
                "open":open, "kept_windows": ordinary.open
            }}}}
        }))
        .unwrap();
        let recovered = state.groups["A"]
            .live_manual
            .window_session
            .as_ref()
            .unwrap();
        assert_eq!(recovered.kept_windows.as_ref(), Some(&ordinary.open));
        let plan = transition(recovered, Some(&expected), None);
        let rebuilt = transition(recovered, Some(&expected), Some(&expected));
        assert_eq!(rebuilt.next.open, [host(5, "Report"), host(6, "Log")]);
        assert!(!rebuilt.next.incomplete);
        assert!(plan.remember.is_none());
        assert_eq!(plan.next.open, ordinary.open);
    }
}

/// A disabled entry still occupies its name, including when a new live panel has the same caption.
#[test]
fn capture_derives_distinct_names_without_touching_a_typed_one() {
    let mut prior = section(&[host(4, "News")]);
    prior.windows[0].enabled = false;
    prior.windows[0].name = Some("Orders".into());
    let mut current = ordinary();
    current.open[0].window.name = Some("Orders".into());
    let saved = current
        .capture(&PresetTopology::default(), Some(&prior))
        .unwrap()
        .windows;
    assert_eq!(saved.windows[0].name.as_deref(), Some("Orders"));
    assert_eq!(saved.windows[1].name.as_deref(), Some("Orders 2"));
    saved.check().unwrap();
}

/// A new title or selected tab can be published to the current host without losing its entities.
#[test]
fn activation_and_rename_never_rebuild_a_live_dock() {
    let mut session = ordinary();
    session.open[0].window.dock.center = PresetNode::Tabs {
        panels: vec!["Orders".into(), "News".into()],
        active: Some("Orders".into()),
    };
    let mut changed = session.clone();
    changed.open[0].window.name = Some("Moved".into());
    changed.open[0].window.dock.select_tab("News");
    let actions = changed.reconcile(&session.open);
    assert!(actions.close.is_empty() && actions.open.is_empty());
    assert_eq!(actions.update, [changed.open[0].clone()]);
    assert_eq!(perform(session.open, &actions), changed.open);
}

/// A real close survives a write before the next switch, while an absent observation stays enabled.
#[test]
fn explicit_closes_survive_restart_and_return_only_to_valid_slots() {
    let mut session = ordinary();
    let mut prior = section(&session.open);
    prior.windows.push(host(9, "News").window);
    let home = PresetId::from("user.home");
    let dock = session.open[0].window.dock.clone();
    let returned = session
        .close(Uuid::from_u128(1), Some((&home, &dock)))
        .unwrap();
    assert_eq!(returned.panel, "Orders");
    assert!(
        session
            .close(Uuid::from_u128(2), Some((&home, &dock)))
            .is_none()
    );
    let mut state = PresetState::default();
    state.group_mut("A").live_manual.window_session = Some(session);
    let restored: PresetState = serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
    let saved = restored.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    let captured = saved.capture(&dock, Some(&prior)).unwrap();
    assert_eq!(captured.dock.panel_names(), ["Orders"]);
    assert_eq!(captured.windows.windows.len(), 2);
    assert!(!captured.windows.get(Uuid::from_u128(2)).unwrap().enabled);
    assert!(captured.windows.get(Uuid::from_u128(9)).unwrap().enabled);
}

/// A damaged sibling never suppresses a recorded close when rebuilding from the same selection.
#[test]
fn recovery_combines_an_effective_section_with_surviving_close_events() {
    let mut active = ordinary();
    let preset = PresetId::from("user.one");
    let windows = section(&active.open);
    let here = WindowTarget {
        preset: &preset,
        windows: &windows,
        entered: 1,
        owner: true,
    };
    active.kept_windows = Some(Vec::new());
    active.close(Uuid::from_u128(2), None);
    let mut raw = json!(active);
    *raw.get_mut("open").unwrap() = json!("broken");
    let state: PresetState = serde_json::from_value(json!({
        "format": FORMAT, "groups":{"A":{"live_manual":{"window_session":raw}}}
    }))
    .unwrap();
    let damaged = state.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    let plan = damaged.switch(&PresetTopology::default(), Some(here), Some(here));
    assert!(plan.remember.is_none());
    assert_eq!(plan.actions.open.len(), 1);
    assert_eq!(plan.actions.open[0].window.id, Uuid::from_u128(1));
    let image = plan
        .next
        .capture(&PresetTopology::default(), Some(&windows))
        .unwrap();
    assert!(!image.windows.windows[1].enabled);
}

/// Journal order wins over map iteration order. A waiting terminal must not duplicate the hosts
/// or overwrite its own edits before it inherits ownership with its own AUTO scope.
#[test]
fn selection_order_survives_restart_and_only_one_terminal_opens_the_set() {
    let preset = PresetId::from("user.shared");
    let dock = PresetTopology::default();
    let a = section(&[host(4, "Log")]);
    let b = section(&[host(5, "Report")]);
    let mut state = PresetState::default();
    let mode = PresetMode::Auto;
    let first = WindowClaim {
        group: "Z",
        mode,
        preset: &preset,
        entered: state.next_window_entry().unwrap(),
        windows: &a,
        scope: Some(71),
    };
    let initial = ownership(mode, &preset, None, std::slice::from_ref(&first));
    let one = ordinary().switch(&dock, None, Some(initial.target(&first)));
    assert_eq!(one.actions.open, [host(4, "Log")]);
    state.group_mut("Z").live_auto.window_session = Some(one.next);
    let second = WindowClaim {
        group: "A",
        entered: state.next_window_entry().unwrap(),
        windows: &b,
        scope: Some(92),
        ..first
    };
    let claims = [second, first];
    let both = ownership(mode, &preset, Some(&first), &claims);
    let waiting = ordinary().switch(&dock, None, Some(both.target(&second)));
    assert!(waiting.actions.open.is_empty());
    assert!(waiting.next.open.is_empty());
    assert_eq!(waiting.next.kept_windows, Some(ordinary().open));
    state.group_mut("A").live_auto.window_session = Some(waiting.next);

    let restored: PresetState = serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
    let claims = claims.map(|claim| {
        let session = restored.groups[claim.group]
            .live_auto
            .window_session
            .as_ref()
            .unwrap();
        let order = session.claim.as_ref().unwrap();
        assert_eq!(order.preset, preset);
        WindowClaim {
            entered: order.entered,
            ..claim
        }
    });
    let after = ownership(mode, &preset, None, &claims);
    assert_eq!(after.owner.unwrap().group, "Z");
    let next = ownership(mode, &preset, after.owner, &claims[..1]);
    assert_eq!(next.retire, Some("Z"));
    assert_eq!(next.owner.unwrap().scope, Some(92));
    let waiting = restored.groups["A"]
        .live_auto
        .window_session
        .as_ref()
        .unwrap();
    let takeover = waiting.switch(
        &dock,
        Some(after.target(&second)),
        Some(next.target(&second)),
    );
    assert!(takeover.remember.is_none());
    assert_eq!(takeover.actions.open, [host(5, "Report")]);
    let release = takeover
        .next
        .switch(&dock, Some(next.target(&second)), None);
    assert_eq!(release.actions.close, [Uuid::from_u128(5)]);
    assert_eq!(release.next.open, ordinary().open);
}

/// Apply the section's name and panel budgets on recovery without poisoning later valid records.
#[test]
fn followup_live_recovery_checks_names_and_panel_budget_across_hosts() {
    let first = host(1, "News");
    let mut duplicate = host(2, "Orders");
    duplicate.window.name = Some(" News ".into());
    let mut excessive = host(3, "All");
    excessive.window.dock.center = PresetNode::Tabs {
        panels: (0..64).map(|i| format!("Log~{i:04}")).collect(),
        active: None,
    };
    let last = host(4, "Log");
    let state: PresetState = serde_json::from_value(json!({
        "format": FORMAT, "groups":{"A":{"live_manual":{"window_session":{
            "open":[first, duplicate, excessive, last],
            "kept_windows":[first, duplicate, excessive, last]
        }}}}
    }))
    .unwrap();
    let session = state.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    duplicate.window.name = Some("News 2".into());
    assert_eq!(
        session.open,
        [first.clone(), duplicate.clone(), last.clone()]
    );
    assert_eq!(session.kept_windows, Some(vec![first, duplicate, last]));
    assert!(session.incomplete);
}

/// A valid empty kept set and a list whose every record was lost have different meanings.
#[test]
fn followup_all_damaged_kept_entries_cannot_hide_the_original_desktop() {
    let desktop = ordinary();
    for (kept, valid) in [(json!([null]), false), (json!([]), true)] {
        let state: PresetState = serde_json::from_value(json!({
            "format": FORMAT, "groups":{"A":{"live_auto":{"window_session":{
                "open":desktop.open, "kept_windows":kept
            }}}}
        }))
        .unwrap();
        let recovered = state.groups["A"].live_auto.window_session.as_ref().unwrap();
        assert_eq!(recovered.kept_windows.is_some(), valid);
        let set = section(&[host(8, "Log")]);
        let active = transition(recovered, None, Some(&set));
        let back = transition(&active.next, Some(&set), None);
        let expected = if valid {
            Vec::new()
        } else {
            desktop.open.clone()
        };
        assert_eq!(back.next.open, expected);
    }
}

/// Live captions are not identities. Two same-kind detached panels must survive a journal reload.
#[test]
fn delta_repeated_live_titles_are_disambiguated_without_dropping_windows() {
    let first = host(1, "Orders");
    let mut second = host(2, "Orders~abcd");
    second.window.name.clone_from(&first.window.name);
    let state: PresetState = serde_json::from_value(json!({
        "format": FORMAT,"groups":{"A":{"live_manual":{"window_session":{
            "open":[first, second],"kept_windows":[first, second],
            "remembered":{"user.home":[first, second]}
        }}}}
    }))
    .unwrap();
    let session = state.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    assert!(!session.incomplete);
    for list in [
        &session.open,
        session.kept_windows.as_ref().unwrap(),
        &session.remembered["user.home"],
    ] {
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].window.id, second.window.id);
        assert_ne!(list[0].window.name, list[1].window.name);
        section(list).check().unwrap();
    }
}

/// One damaged host cannot roll back a surviving move or discard a new detachment.
#[test]
fn delta_repair_retains_live_moves_and_extra_detachments() {
    let mut moved = host(4, "Log");
    moved.window.rect.x = 365;
    let extra = host(5, "Report");
    let state: PresetState = serde_json::from_value(json!({
        "format":FORMAT, "groups":{"A":{"live_manual":{"window_session":{
            "open":[null,moved,extra],"kept_windows":[]
        }}}}
    }))
    .unwrap();
    let damaged = state.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    let preset = PresetId::from("user.layout");
    let windows = section(&[host(3, "News"), host(4, "Log")]);
    let target = WindowTarget {
        preset: &preset,
        windows: &windows,
        entered: 1,
        owner: true,
    };
    let repaired = damaged.switch(&PresetTopology::default(), Some(target), Some(target));
    assert!(repaired.remember.is_none());
    assert_eq!(repaired.next.open, [host(3, "News"), moved, extra]);
    assert!(repaired.actions.close.is_empty());
    assert!(repaired.actions.moves.is_empty());
    assert_eq!(repaired.actions.open, [host(3, "News")]);
    assert!(!repaired.next.incomplete);
    assert_eq!(
        repaired.next.reconcile(&repaired.next.open),
        WindowActions::default()
    );
}

/// The first reconciliation of an unmanaged desktop makes its surviving hosts capturable.
#[test]
fn delta_ordinary_desktop_recovers_without_visiting_a_managed_preset() {
    let state: PresetState = serde_json::from_value(json!({
        "format":FORMAT,"groups":{"A":{"live_auto":{"window_session":{
            "open":[null,host(4,"Log")]
        }}}}
    }))
    .unwrap();
    let damaged = state.groups["A"].live_auto.window_session.as_ref().unwrap();
    let repaired = transition(damaged, None, None);
    assert_eq!(repaired.actions, WindowActions::default());
    let saved = repaired
        .next
        .capture(&PresetTopology::default(), None)
        .unwrap();
    assert_eq!(saved.windows, section(&[host(4, "Log")]));
}

/// An empty host image must not make an older build refuse an otherwise legacy journal.
#[test]
fn delta_empty_sessions_do_not_raise_the_format() {
    let mut state = PresetState::default();
    state.group_mut("A").live_manual.window_session = Some(WindowSession::default());
    state.group_mut("B").live_auto.window_session = Some(WindowSession::default());
    let bytes = state.journal_bytes().unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(doc["format"], 1);
    assert!(doc.pointer("/groups/A/live_manual").is_none());
    assert!(doc.pointer("/groups/B/live_auto").is_none());
}

/// Delete and undo transfer the local addresses too, even after an import claims the old id.
#[test]
fn delta_deleting_and_restoring_a_preset_transfers_its_window_history() {
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let root = tempfile::tempdir().unwrap();
        let mut state = PresetState::default();
        let p = user::snapshot("Taken", mode, Sections::new()).unwrap();
        let id = state.add_user(root.path(), p.clone(), &[], false).unwrap();
        let mut item = host(4, "Report");
        item.slot = Some(PanelSlot {
            preset: id.clone(),
            panel: "Report".into(),
        });
        for group in ["A", "B"] {
            let g = state.group_mut(group);
            let live = if mode == PresetMode::Manual {
                &mut g.live_manual
            } else {
                &mut g.live_auto
            };
            live.window_session = Some(WindowSession {
                remembered: BTreeMap::from([(id.0.clone(), vec![item.clone()])]),
                ..Default::default()
            });
        }
        let removed = state.remove_user(root.path(), &id).unwrap();
        let raw: Value = serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
        assert_eq!(raw["format"], 1);
        assert!(!raw.to_string().contains(&id.0));
        assert_eq!(state.add_user(root.path(), p, &[], false).unwrap(), id);
        let (restored, _) = state
            .restore_user_with_names(root.path(), &removed, &[])
            .unwrap();
        assert_ne!(restored, id);
        for group in ["A", "B"] {
            let g = &state.groups[group];
            let live = if mode == PresetMode::Manual {
                &g.live_manual
            } else {
                &g.live_auto
            };
            let remembered = &live.window_session.as_ref().unwrap().remembered;
            assert!(!remembered.contains_key(&id.0));
            let original = &remembered[&restored.0][0];
            assert_eq!(original.window, item.window);
            assert_eq!(original.slot.as_ref().unwrap().preset, restored);
        }
    }
}

/// A caption is disposable. Oversize, malformed or repeated titles cannot eat healthy hosts.
#[test]
fn damaged_titles_and_long_unicode_collisions_are_recoverable() {
    let mut first = host(1, "Orders");
    first.window.name = Some("Ω".repeat(64));
    let mut second = host(2, "Log");
    second.window.name.clone_from(&first.window.name);
    let mut third = json!(host(3, "Report"));
    *third.pointer_mut("/window/name").unwrap() = json!(1);
    let state: PresetState = serde_json::from_value(json!({
        "format": FORMAT,"groups":{"A":{"live_manual":{"window_session":{
            "open":[first,second,third]
        }}}}
    }))
    .unwrap();
    let session = state.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    assert!(!session.incomplete);
    assert_eq!(session.open.len(), 3);
    assert_eq!(
        session.open[1].window.name,
        Some(format!("{} 2", "Ω".repeat(62)))
    );
    assert!(session.open[2].window.name.is_none());
    section(&session.open).check().unwrap();
}

/// The deleting terminal has already selected the fallback. The other terminal owns newer
/// windows and does not receive its retirement callback until after the catalogue entry is gone.
#[test]
fn late_departure_stays_out_of_memory_and_undo_remaps_its_latest_slots() {
    use crate::config::presets::mode_default;
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        for collision in [false, true] {
            for archived in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let mut state = PresetState::default();
                let p = user::snapshot("Original", mode, Sections::new()).unwrap();
                let id = state.add_user(root.path(), p.clone(), &[], false).unwrap();
                let mut latest = host(6, "Report");
                latest.slot = Some(PanelSlot {
                    preset: id.clone(),
                    panel: "Report".into(),
                });
                let windows = section(&[host(4, "Log")]);
                let owner = WindowTarget {
                    preset: &id,
                    windows: &windows,
                    entered: 1,
                    owner: true,
                };
                let dock = PresetTopology::default();
                let mut active = WindowSession::default()
                    .switch(&dock, None, Some(owner))
                    .next;
                if archived {
                    active.remembered.insert(id.0.clone(), vec![host(4, "Log")]);
                }
                active.open.push(latest.clone());
                if mode == PresetMode::Manual {
                    state.group_mut("A").active_manual = id.clone();
                    state.group_mut("B").active_manual = id.clone();
                } else {
                    state.active_auto = id.clone();
                }
                *local_session(state.group_mut("B"), mode) = Some(active);
                state.switch_plan("A", mode, &mode_default(mode), Sections::new(), |_| {
                    Sections::new()
                });
                let removed = state.remove_user(root.path(), &id).unwrap();

                let session = local_session(state.group_mut("B"), mode);
                let leave = session.as_ref().unwrap().switch(&dock, Some(owner), None);
                assert!(!leave.next.remembered.contains_key(&id.0));
                assert!(leave.remember.is_none());
                *session = Some(leave.next);
                let wire = state.journal_bytes().unwrap();
                assert!(!String::from_utf8(wire).unwrap().contains(&id.0));

                if collision {
                    assert_eq!(state.add_user(root.path(), p, &[], false).unwrap(), id);
                }
                let (new, _) = state
                    .restore_user_with_names(root.path(), &removed, &[])
                    .unwrap();
                assert_eq!(new != id, collision);
                let restored = local_session(state.group_mut("B"), mode).as_ref().unwrap();
                assert_eq!(restored.remembered.len(), 1);
                let hosts = &restored.remembered[&new.0];
                assert_eq!(hosts.len(), 2);
                assert_eq!(hosts[1].window, latest.window);
                let home = &latest.window.dock;
                assert_eq!(
                    hosts[1].return_slot(Some((&new, home))).unwrap().panel,
                    "Report"
                );
                if collision {
                    assert!(hosts[1].return_slot(Some((&id, home))).is_none());
                }
            }
        }
    }
}

/// A lost close notification cannot let a definition reclaim a panel owned by a new detachment.
#[test]
fn late_repair_skips_definition_panels_owned_by_live_survivors() {
    let extra = host(9, "Report");
    let state: PresetState = serde_json::from_value(json!({
        "format":FORMAT,"groups":{"A":{"live_manual":{"window_session":{
            "open":[null,extra],"closed":"damaged","kept_windows":[]
        }}}}
    }))
    .unwrap();
    let session = state.groups["A"]
        .live_manual
        .window_session
        .as_ref()
        .unwrap();
    let mut old = host(3, "Log");
    old.window.dock.center = PresetNode::Tabs {
        panels: vec!["Report".into(), "Log".into()],
        active: Some("Report".into()),
    };
    let preset = PresetId::from("user.home");
    let windows = section(&[old]);
    let target = WindowTarget {
        preset: &preset,
        windows: &windows,
        entered: 1,
        owner: true,
    };
    let repaired = session.switch(&PresetTopology::default(), Some(target), Some(target));
    assert_eq!(repaired.next.open[0].window.dock.panel_names(), ["Log"]);
    assert_eq!(repaired.next.open[1], extra);
    let captured = repaired
        .next
        .capture(&PresetTopology::default(), Some(&windows))
        .unwrap();
    captured.windows.check().unwrap();
    assert_eq!(
        captured.windows.panel_names().collect::<Vec<_>>(),
        ["Log", "Report"]
    );
}

/// A terminal's next deliberate choice expires the late departure, including in AUTO.
/// The deleted set stays out of the journal while the user is still deciding whether to undo.
#[test]
fn abandoning_delete_undo_drops_the_transient_window_list() {
    use crate::config::presets::mode_default;
    for mode in [PresetMode::Manual, PresetMode::Auto] {
        let root = tempfile::tempdir().unwrap();
        let mut state = PresetState::default();
        let p = user::snapshot("Taken", mode, Sections::new()).unwrap();
        let id = state.add_user(root.path(), p, &[], false).unwrap();
        let dock = PresetTopology::default();
        let windows = section(&[host(4, "Log")]);
        let old = WindowTarget {
            preset: &id,
            windows: &windows,
            entered: 4,
            owner: true,
        };
        let active = WindowSession::default().switch(&dock, None, Some(old)).next;
        *local_session(state.group_mut("B"), mode) = Some(active);
        let removed = state.remove_user(root.path(), &id).unwrap();
        let session = local_session(state.group_mut("B"), mode);
        let leave = session.as_ref().unwrap().switch(&dock, Some(old), None);
        assert!(leave.next.deleted.as_ref().unwrap().late.is_some());
        *session = Some(leave.next);
        let wire: Value = serde_json::from_slice(&state.journal_bytes().unwrap()).unwrap();
        assert_eq!(wire["format"], 1);
        drop(removed);
        state.switch_plan("B", mode, &mode_default(mode), Sections::new(), |_| {
            Sections::new()
        });
        assert!(local_session(state.group_mut("B"), mode).is_none());
    }
}

/// Undo may beat the last close callback. Remap the still-live claim and its slots before it exits.
#[test]
fn undo_before_retirement_remaps_the_active_claim() {
    let root = tempfile::tempdir().unwrap();
    let mut state = PresetState::default();
    let mode = PresetMode::Manual;
    let p = user::snapshot("Restore", mode, Sections::new()).unwrap();
    let id = state.add_user(root.path(), p.clone(), &[], false).unwrap();
    let mut active = ordinary();
    active.claim = Some(WindowOrder {
        preset: id.clone(),
        entered: 4,
    });
    active.open[0].slot.as_mut().unwrap().preset = id.clone();
    *local_session(state.group_mut("B"), mode) = Some(active);
    let removed = state.remove_user(root.path(), &id).unwrap();
    state.add_user(root.path(), p, &[], false).unwrap();
    let (new, _) = state
        .restore_user_with_names(root.path(), &removed, &[])
        .unwrap();
    assert_ne!(new, id);
    let active = local_session(state.group_mut("B"), mode).as_ref().unwrap();
    assert_eq!(active.claim.as_ref().unwrap().preset, new);
    assert_eq!(active.open[0].slot.as_ref().unwrap().preset, new);
    assert!(active.deleted.is_none());
}
