//! A docked panel's temporary place is distinct from an editor-built separate window.

use super::*;

/// A real tab detaches, closes and returns without disturbing either neighbour.
fn round_trip(t: &mut Terminal, mode: PresetMode) {
    if mode == PresetMode::Auto {
        t.backend.update(&mut t.cx, |b, c| {
            assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
        });
        t.settle();
    }
    let names = ["Orders", "Report", "News"];
    let id = save(t, mode, &names, BlocksSection::default(), Some(Vec::new()));
    t.choose(&id);
    let order =
        |t: &mut Terminal| t.with_shell(|s, _, c| s.dock.read(c).topology_by_name(c).panel_names());
    assert_eq!(order(t), names);
    t.act(|s, _, c| s.defer_detach_panel("Report".into(), true, c));
    assert_eq!(order(t), ["Orders", "News"]);
    let hosts = secondary(t);
    assert_eq!(hosts.len(), 1);
    t.backend.read_with(&t.cx, |b, _| {
        assert!(b.detached.is_empty());
        let fields = b
            .presets
            .resolved(GROUP, &id, |p| crate::shell::presets::factory(mode, p));
        let set = moon_core::config::presets::sections::windows::effective(&fields, mode)
            .unwrap()
            .unwrap();
        assert_eq!(set.windows.len(), 1);
        assert_eq!(set.windows[0].dock.panel_names(), ["Report"]);
    });
    let child = hosts[0];
    assert!(VisualTestContext::from_window(child, &t.cx).simulate_close());
    child
        .update(&mut t.cx, |_, w, _| w.remove_window())
        .unwrap();
    t.settle();
    assert!(secondary(t).is_empty());
    assert_eq!(order(t), names);
    assert!(
        !t.backend
            .read_with(&t.cx, |b, _| b.is_detached(GROUP, "Report"))
    );
}

/// A MANUAL managed detachment is an edit of this preset.
#[test]
fn managed_panel_returns_to_its_manual_slot() {
    run(
        concat!(module_path!(), "::managed_panel_returns_to_its_manual_slot"),
        |t| round_trip(t, PresetMode::Manual),
    );
}

/// AUTO releases only the owner's slot and never writes a Classic spec.
#[test]
fn marked_auto_panel_returns_to_its_own_slot() {
    run(
        concat!(
            module_path!(),
            "::marked_auto_panel_returns_to_its_own_slot"
        ),
        |t| round_trip(t, PresetMode::Auto),
    );
}

/// Switch through the same mode observer as the live picker.
fn flip(t: &mut Terminal, mode: WorkspaceMode) {
    t.backend.update(&mut t.cx, |b, c| {
        assert!(b.set_workspace_mode(GROUP, mode, c));
    });
    t.settle();
}

/// An AUTO detachment with the same name must leave a suspended MANUAL spec untouched.
#[test]
fn an_auto_panel_never_consumes_the_manual_return_address() {
    run(
        concat!(
            module_path!(),
            "::an_auto_panel_never_consumes_the_manual_return_address"
        ),
        |t| {
            let manual = save(
                t,
                PresetMode::Manual,
                &["Report", "Orders"],
                Default::default(),
                None,
            );
            t.choose(&manual);
            t.act(|s, _, c| s.defer_detach_panel("Report".into(), false, c));
            let original = t.backend.read_with(&t.cx, |b, _| json!(b.detached));
            assert_eq!(original.as_array().unwrap().len(), 1);
            flip(t, WorkspaceMode::AutoTrading);
            let auto = save(
                t,
                PresetMode::Auto,
                &["Report", "Orders"],
                Default::default(),
                None,
            );
            t.choose(&auto);
            t.act(|s, _, c| s.defer_detach_panel("Report".into(), false, c));
            assert_eq!(secondary(t).len(), 1);
            t.backend
                .read_with(&t.cx, |b, _| assert_eq!(json!(b.detached), original));
            flip(t, WorkspaceMode::Classic);
            assert_eq!(secondary(t).len(), 1);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(
                    b.detached_panel_windows
                        .contains_key(&(GROUP.into(), "Report".into()))
                );
                assert_eq!(json!(b.detached), original);
            });
        },
    );
}

/// A tab opened with + belongs to the actual strip even though its template never mentioned it.
#[test]
fn a_new_tab_returns_to_the_strip_that_detached_it() {
    run(
        concat!(
            module_path!(),
            "::a_new_tab_returns_to_the_strip_that_detached_it"
        ),
        |t| {
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders", "Report"],
                Default::default(),
                Some(vec![]),
            );
            t.choose(&id);
            t.backend.update(&mut t.cx, |b, c| {
                b.dock_open_requests
                    .push(crate::shell::docks::DockOpenRequest {
                        group: GROUP.into(),
                        name: "News",
                        strip: Some(vec!["Orders".into()]),
                    });
                c.notify();
            });
            t.settle();
            let names = |t: &mut Terminal| {
                t.with_shell(|s, _, c| s.dock.read(c).topology_by_name(c).panel_names())
            };
            let before = names(t);
            assert_eq!(before, ["Orders", "News", "Report"]);
            t.act(|s, _, c| s.defer_detach_panel("News".into(), false, c));
            assert_eq!(names(t), ["Orders", "Report"]);
            let child = secondary(t)[0];
            assert!(VisualTestContext::from_window(child, &t.cx).simulate_close());
            child
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert_eq!(names(t), before);
            t.backend
                .read_with(&t.cx, |b, _| assert!(!b.is_detached(GROUP, "News")));
        },
    );
}

/// Changing modes releases a MANUAL panel even after a second, managed AUTO desktop.
#[test]
fn a_parked_panel_has_one_home_across_modes() {
    run(
        concat!(module_path!(), "::a_parked_panel_has_one_home_across_modes"),
        |t| {
            let plain = save(
                t,
                PresetMode::Manual,
                &["Orders", "Report"],
                Default::default(),
                None,
            );
            t.choose(&plain);
            t.act(|s, _, c| s.defer_detach_panel("Report".into(), false, c));
            let saved = t.backend.read_with(&t.cx, |b, _| json!(b.detached));
            let managed = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![separate(94, &["News"])]),
            );
            t.choose(&managed);
            flip(t, WorkspaceMode::AutoTrading);
            let auto = save(
                t,
                PresetMode::Auto,
                &["Orders"],
                Default::default(),
                Some(vec![separate(95, &["Report"])]),
            );
            t.choose(&auto);
            flip(t, WorkspaceMode::Classic);
            t.choose(&plain);
            assert_eq!(secondary(t).len(), 1);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(json!(b.detached), saved);
                assert!(
                    b.detached_panel_windows
                        .contains_key(&(GROUP.into(), "Report".into()))
                );
                assert!(
                    b.presets.groups[GROUP]
                        .live_auto
                        .window_session
                        .as_ref()
                        .is_none_or(|s| s.kept_windows.is_none())
                );
            });
        },
    );
}

/// An AUTO panel and a pre-existing native chart need distinct return addresses.
#[test]
fn the_first_auto_panel_keeps_its_slot_beside_a_native_chart() {
    run(
        concat!(
            module_path!(),
            "::the_first_auto_panel_keeps_its_slot_beside_a_native_chart"
        ),
        |t| {
            let plain = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&plain);
            crate::chart_tabs::tests::desktop::detach(t, FIRST, 7);
            let chart = secondary(t)[0];
            flip(t, WorkspaceMode::AutoTrading);
            let auto = save(
                t,
                PresetMode::Auto,
                &[FIRST, "Report"],
                Default::default(),
                None,
            );
            t.choose(&auto);
            t.act(|s, _, c| s.defer_detach_panel("Report".into(), false, c));
            let hosts = secondary(t);
            assert_eq!(hosts.len(), 2);
            assert!(hosts.contains(&chart));
            let taken = t.with_shell(|s, w, c| {
                crate::shell::presets::windows::open_windows(
                    s.backend.read(c),
                    GROUP,
                    PresetMode::Auto,
                    w,
                    c,
                )
                .unwrap()
            });
            assert_eq!(
                taken.0.windows.len(),
                2,
                "a new preset must see both live windows"
            );
            let panels = taken.0.panel_names().collect::<Vec<_>>();
            assert!(panels.iter().any(|name| name == "Report"));
            t.with_shell(|s, w, c| {
                let mut fields = s.preset_snapshot(w, c).expect("current layout");
                assert!(
                    crate::shell::presets::windows::take_open(
                        s.backend.read(c),
                        GROUP,
                        PresetMode::Auto,
                        &mut fields,
                        w,
                        c,
                    )
                    .unwrap()
                );
                let copy = moon_core::config::presets::sections::windows::effective(
                    &fields,
                    PresetMode::Auto,
                )
                .unwrap()
                .unwrap();
                assert_eq!(copy.panel_names().collect::<Vec<_>>(), panels);
                assert!(fields.contains_key("auto_windows") && !fields.contains_key("windows"));
            });
            assert!(panels.iter().any(|name| {
                matches!(
                    taken
                        .1
                        .entries
                        .get(name)
                        .and_then(|entry| entry.settings.as_ref()),
                    Some(moon_core::config::presets::sections::blocks::BlockSettings::Chart(_))
                )
            }));
            let panel = *hosts.iter().find(|h| **h != chart).unwrap();
            assert!(gpui::VisualTestContext::from_window(panel, &t.cx).simulate_close());
            panel
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert_eq!(secondary(t), [chart]);
            assert!(t.with_shell(|s, _, c| {
                s.dock
                    .read(c)
                    .topology_by_name(c)
                    .panel_names()
                    .iter()
                    .any(|name| name == "Report")
            }));
            flip(t, WorkspaceMode::Classic);
            assert_eq!(secondary(t), [chart]);
        },
    );
}
