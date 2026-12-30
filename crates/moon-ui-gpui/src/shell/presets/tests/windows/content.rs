//! A panel and its preferences belong to one physical dock.

use super::*;

/// A partial Settings reset must leave the child's reservation in force.
#[test]
fn dock_reset_does_not_duplicate_a_local_detachment() {
    run(
        concat!(
            module_path!(),
            "::dock_reset_does_not_duplicate_a_local_detachment"
        ),
        |t| {
            let id = save(
                t,
                PresetMode::Manual,
                &["Report", "Orders"],
                Default::default(),
                Some(vec![]),
            );
            t.choose(&id);
            t.act(|s, _, c| s.defer_detach_panel("Orders".into(), false, c));
            let child = secondary(t);
            assert_eq!(child.len(), 1);
            t.act(|s, w, c| {
                s.reset_preset_dock(w, c);
            });
            assert_eq!(secondary(t), child);
            t.with_shell(|s, _, c| {
                assert_eq!(s.dock.read(c).topology_by_name(c).panel_names(), ["Report"]);
                let b = s.backend.read(c);
                assert!(b.is_detached(GROUP, "Orders"));
                assert_eq!(
                    b.preset_windows.live[&child[0].window_id()]
                        .item
                        .window
                        .dock
                        .panel_names(),
                    ["Orders"]
                );
            });
        },
    );
}

/// Keep both terminals on the same definition with a disabled Assets window reserved.
fn disabled_assets(t: &mut Terminal) -> PresetId {
    t.open_peer(PEER, [1450., 800.]);
    for group in [GROUP, PEER] {
        t.backend.update(&mut t.cx, |b, c| {
            assert!(b.set_workspace_mode(group, WorkspaceMode::AutoTrading, c));
        });
        t.settle();
    }
    let mut child = separate(121, &[]);
    child.enabled = false;
    child.dock.center = moon_core::config::presets::PresetNode::Tabs {
        panels: vec!["Report".into(), "Assets".into()],
        active: Some("Report".into()),
    };
    let id = save(
        t,
        PresetMode::Auto,
        &["Orders"],
        Default::default(),
        Some(vec![child]),
    );
    t.choose(&id);
    assert!(secondary(t).is_empty());
    t.backend.read_with(&t.cx, |b, _| {
        assert!(b.preset_windows.owners.contains_key(GROUP));
        assert!(b.is_detached(PEER, "Assets"));
    });
    id
}

/// Drive the same surface request as the toolbar, leaving native focus to the target.
fn request_assets(t: &mut Terminal, group: &str) {
    t.backend.update(&mut t.cx, |b, c| {
        assert!(b.request_assets_surface(group));
        c.notify();
    });
    t.settle();
}

/// An explicit owner reveal enables only the local child and selects the requested tab.
#[test]
fn assets_reopens_only_the_owners_disabled_window() {
    run(
        concat!(
            module_path!(),
            "::assets_reopens_only_the_owners_disabled_window"
        ),
        |t| {
            let id = disabled_assets(t);
            request_assets(t, GROUP);
            let hosts = secondary(t);
            assert_eq!(hosts.len(), 1);
            let handle = hosts[0];
            let mut v = VisualTestContext::from_window(handle, &t.cx);
            v.simulate_frame();
            t.backend.read_with(&t.cx, |b, c| {
                use moon_core::config::presets::PresetNode;
                let live = &b.preset_windows.live[&handle.window_id()];
                assert_eq!(live.binding.group, GROUP);
                let area = crate::window::preset_window::tests::installed(live.handle, c);
                let center = crate::shell::presets::topology::raw_pixels(&area).center;
                assert!(matches!(center, PresetNode::Tabs { active: Some(ref name), .. } if name == "Assets"));
                let fields = b.presets.resolved(GROUP, &id, |_| Default::default());
                assert_eq!(fields["windows"]["windows"][0]["enabled"], true);
                assert_eq!(fields["auto_windows"]["windows"][0]["enabled"], false);
                let peer = b.presets.resolved(PEER, &id, |_| Default::default());
                assert_eq!(peer["auto_windows"]["windows"][0]["enabled"], false);
                assert!(!peer.contains_key("windows"));
            });
            t.with_shell(|s, _, c| assert_eq!(s.preset_pixels(c).0.panel_names(), ["Orders"]));
            request_assets(t, GROUP);
            assert_eq!(secondary(t), hosts);
        },
    );
}

/// A standby never records a delayed open. It reports a closed owner or raises its live view.
#[test]
fn standby_assets_reports_a_disabled_owner_then_raises_the_owners_window() {
    run(
        concat!(
            module_path!(),
            "::standby_assets_reports_a_disabled_owner_then_raises_the_owners_window"
        ),
        |t| {
            let id = disabled_assets(t);
            let (peer, root) = t.peer.clone().unwrap();
            request_assets(t, PEER);
            assert!(secondary(t).is_empty());
            peer.read_with(&t.cx, |s, _| {
                let text = s.picker.notices.info.as_deref().expect("owner notice");
                assert!(
                    text.contains("Assets") && text.contains("terminal"),
                    "{text}"
                );
            });
            request_assets(t, GROUP);
            let child = secondary(t)[0];
            root.update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            t.settle();
            t.cx.update(|c| assert_eq!(c.active_window(), Some(root.into())));
            request_assets(t, PEER);
            assert_eq!(secondary(t), [child]);
            t.backend.read_with(&t.cx, |b, c| {
                assert_eq!(c.active_window(), Some(child));
                let fields = b.presets.resolved(PEER, &id, |_| Default::default());
                assert!(!fields.contains_key("windows"));
                assert_eq!(fields["auto_windows"]["windows"][0]["enabled"], false);
            });
        },
    );
}

/// Header navigation must uncover the child tab without creating another shared copy.
#[test]
fn auto_assets_reveal_preserves_the_main_and_selects_the_secondary_tab() {
    run(
        concat!(
            module_path!(),
            "::auto_assets_reveal_preserves_the_main_and_selects_the_secondary_tab"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
            });
            t.settle();
            let mut child = separate(3, &[]);
            child.dock.center = moon_core::config::presets::PresetNode::Tabs {
                panels: vec!["Report".into(), "Assets".into()],
                active: Some("Report".into()),
            };
            let id = save(
                t,
                PresetMode::Auto,
                &["Orders"],
                Default::default(),
                Some(vec![child]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            let mut view = VisualTestContext::from_window(host, &t.cx);
            view.simulate_frame();
            let show = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, cx| {
                    assert!(b.is_detached(GROUP, "Assets"));
                    assert_eq!(
                        b.preset_windows.panel_window(GROUP, "Assets"),
                        Some(host.window_id())
                    );
                    let live = &b.preset_windows.live[&host.window_id()];
                    assert!(live.current(b));
                    let item = &live.item.window;
                    let dock = crate::window::preset_window::tests::installed(live.handle, cx);
                    let painted = crate::shell::presets::topology::raw_pixels(&dock);
                    assert_eq!(painted.center, item.dock.center);
                    let moon_core::config::presets::PresetNode::Tabs { active, .. } =
                        &item.dock.center
                    else {
                        panic!("missing strip")
                    };
                    active.clone().unwrap()
                })
            };
            assert_eq!(show(t), "Report");
            t.backend.update(&mut t.cx, |b, c| {
                assert!(b.request_assets_surface(GROUP));
                c.notify();
            });
            t.settle();
            view.simulate_frame();
            t.with_shell(|s, _, c| {
                assert_eq!(s.dock.read(c).topology_by_name(c).panel_names(), ["Orders"]);
                assert!(
                    !s.backend
                        .read(c)
                        .auto_dock_topology()
                        .unwrap()
                        .panel_names()
                        .iter()
                        .any(|n| n == "Assets")
                );
            });
            assert_eq!(show(t), "Assets");
        },
    );
}

/// A clean profile has no remembered style to hide a lost dock preference.
#[test]
fn a_secondary_book_applies_its_explicit_dock_style() {
    use moon_core::config::BookKind;
    run(
        concat!(
            module_path!(),
            "::a_secondary_book_applies_its_explicit_dock_style"
        ),
        |t| {
            let mut child = separate(1, &["ExchangeBooks"]);
            child.dock.exchange_books = Some(BookKind::Bars);
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![child]),
            );
            t.choose(&id);
            let book = copies::books(t).remove(0);
            assert_eq!(
                book.read_with(&t.cx, |p, c| p.displayed_kind(c)),
                BookKind::Bars
            );
        },
    );
}

/// Closing a single local AUTO panel never converts a built-in into an empty managed desktop.
#[test]
fn the_first_builtin_auto_detach_does_not_park_a_native_chart_on_return() {
    run(
        concat!(
            module_path!(),
            "::the_first_builtin_auto_detach_does_not_park_a_native_chart_on_return"
        ),
        |t| {
            let plain = save(t, PresetMode::Manual, &[FIRST], Default::default(), None);
            t.choose(&plain);
            crate::chart_tabs::tests::desktop::detach(t, FIRST, 7);
            let chart = secondary(t)[0];
            t.backend.update(&mut t.cx, |b, c| {
                b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c);
            });
            t.settle();
            let mode = PresetMode::Auto;
            t.choose(&moon_core::config::presets::BUILTIN_FULL_AUTO.into());
            t.act(|s, w, c| {
                let mut state = s.backend.read(c).presets.clone();
                let id = state.active(GROUP, mode);
                assert_eq!(id.0, moon_core::config::presets::BUILTIN_FULL_AUTO);
                let fields =
                    Sections::from([("auto_dock".into(), json!(copies::row(&[FIRST, "Report"])))]);
                state.remember(GROUP, &id, fields.clone());
                let mut ctx = s.lease(mode, w, c);
                ctx.apply(mode, &id, &fields, true);
                ctx.publish(state);
            });
            t.act(|s, _, c| s.defer_detach_panel("Report".into(), false, c));
            let hosts = secondary(t);
            assert_eq!(hosts.len(), 2);
            let child = *hosts.iter().find(|h| **h != chart).unwrap();
            assert!(VisualTestContext::from_window(child, &t.cx).simulate_close());
            child
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            assert_eq!(secondary(t), [chart]);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(
                    crate::shell::presets::windows::effective(&b.presets, GROUP, mode).is_none()
                );
            });
        },
    );
}
