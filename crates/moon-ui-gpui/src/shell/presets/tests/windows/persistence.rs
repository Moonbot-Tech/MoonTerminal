//! Prove the journal cannot outrun either legacy file pair during a window switch.

use super::*;
use crate::{persistence::coordinator::PersistenceCoordinator, startup};
use std::fs;

/// A transient platform allocation failure cannot strand an invisible panel in a managed set.
#[test]
fn a_failed_native_open_reports_once_and_completes_the_same_desktop() {
    use crate::window::preset_window::tests::FailNextOpen;
    run(
        concat!(
            module_path!(),
            "::a_failed_native_open_reports_once_and_completes_the_same_desktop"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = save(
                t,
                mode,
                &["Report", "Orders"],
                Default::default(),
                Some(vec![]),
            );
            t.choose(&id);
            t.cx.update(|app| app.set_global(FailNextOpen));
            t.act(|s, _, c| s.defer_detach_panel("Orders".into(), false, c));
            let before = t.backend.read_with(&t.cx, |b, _| {
                b.presets.groups[GROUP].live_manual.window_session.clone()
            });
            assert!(secondary(t).is_empty());
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(200));
            t.settle();
            let host = secondary(t);
            assert_eq!(host.len(), 1);
            t.with_shell(|s, _, c| {
                let b = s.backend.read(c);
                assert!(s.picker.notices.info.is_some());
                assert_eq!(b.presets.groups[GROUP].live_manual.window_session, before);
                assert_eq!(s.dock.read(c).topology_by_name(c).panel_names(), ["Report"]);
                assert_eq!(
                    b.preset_windows.live[&host[0].window_id()]
                        .item
                        .window
                        .dock
                        .panel_names(),
                    ["Orders"]
                );
            });
            assert!(VisualTestContext::from_window(host[0], &t.cx).simulate_close());
            host[0]
                .update(&mut t.cx, |_, w, _| w.remove_window())
                .unwrap();
            t.settle();
            t.with_shell(|s, _, c| {
                assert_eq!(
                    s.dock.read(c).topology_by_name(c).panel_names(),
                    ["Report", "Orders"]
                )
            });
        },
    );
}

/// A disconnected display must not turn a failed first capture into an authoritative empty set.
#[test]
fn a_failed_initial_capture_keeps_the_old_live_desktop_and_selection() {
    use crate::window::preset_window::geometry::tests::NoDisplays;
    run(
        concat!(
            module_path!(),
            "::a_failed_initial_capture_keeps_the_old_live_desktop_and_selection"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let home = save(t, mode, &["Report", "Orders"], Default::default(), None);
            let away = save(
                t,
                mode,
                &["Log"],
                Default::default(),
                Some(vec![separate(55, &["News"])]),
            );
            t.choose(&home);
            t.act(|s, _, c| s.defer_detach_panel("Orders".into(), false, c));
            let old = secondary(t);
            assert_eq!(old.len(), 1);
            t.cx.update(|app| app.set_global(NoDisplays));
            assert!(!t.act(|s, w, c| s.switch_preset(mode, &away, w, c)));
            t.with_shell(|s, _, c| {
                let b = s.backend.read(c);
                assert_eq!(b.presets.active(GROUP, mode), home);
                assert_eq!(b.detached_panel_windows.len(), 1);
                assert_eq!(s.dock.read(c).topology_by_name(c).panel_names(), ["Report"]);
                assert!(s.picker.notices.info.is_some());
            });
            assert_eq!(secondary(t), old);
            t.cx.update(|app| app.remove_global::<NoDisplays>());
            t.choose(&away);
            assert_eq!(secondary(t).len(), 1);
            t.choose(&home);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.detached.len(), 1);
                assert_eq!(b.detached[0].panel, "Orders");
            });
        },
    );
}

/// Block the last chart file at the physical path while a new selection is pending.
/// A complete retry must still carry both chart files after the dirty bits have been handed off.
#[test]
fn live_switch_retries_both_pairs_after_a_busy_chart_file() {
    run(
        concat!(
            module_path!(),
            "::live_switch_retries_both_pairs_after_a_busy_chart_file"
        ),
        |t| {
            let old = t.backend.read_with(&t.cx, |b, _| b.presets.clone());
            assert!(old.save());
            let before = fs::read(paths::presets_state_path()).unwrap();
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![separate(52, &["News"])]),
            );
            t.choose(&id);
            let busy = paths::chart_hosts_path();
            fs::create_dir(&busy).unwrap();
            let mut writer = PersistenceCoordinator::start();
            t.backend.update(&mut t.cx, |b, _| {
                startup::dispatch_live_persistence(b, &mut writer);
                let ack = writer.finish_pending().expect("pending desktop");
                startup::apply_persistence_ack(b, ack);
                assert!(ack.failed().presets && ack.failed().charts && ack.failed().classic);
                assert!(b.preset_switch_pending);
            });
            assert_eq!(fs::read(paths::presets_state_path()).unwrap(), before);
            fs::remove_dir(&busy).unwrap();
            let mut writer = PersistenceCoordinator::start();
            t.backend.update(&mut t.cx, |b, _| {
                startup::dispatch_live_persistence(b, &mut writer);
                assert_eq!(
                    writer.finish_pending().unwrap().failed(),
                    Default::default()
                );
            });
            let moon_core::config::presets::LoadResult::Loaded(state) =
                moon_core::config::presets::PresetState::load()
            else {
                panic!("missing desktop")
            };
            let image = state.groups[GROUP]
                .live_manual
                .window_session
                .as_ref()
                .unwrap();
            assert_eq!(image.open.len(), 1);
            assert_eq!(image.open[0].window.dock.panel_names(), ["News"]);
            assert!(paths::docks_path().is_file() && paths::detached_path().is_file());
            assert!(paths::charts_path().is_file() && paths::chart_hosts_path().is_file());
        },
    );
}
