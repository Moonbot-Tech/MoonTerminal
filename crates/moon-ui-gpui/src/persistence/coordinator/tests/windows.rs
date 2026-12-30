//! A failed chart or panel image cannot expose a different journal in a live save or on quit.

use super::*;
use crate::{persistence::chart_persist, test_support::fixtures};
use moon_core::config::{
    ChartBucket, paths,
    presets::sections::windows::session::{WindowOrder, WindowSession},
};
use std::fs;

const GROUP: &str = "UNIT_01";

/// A real window claim distinguishes these saves from the independent legacy classes.
fn transition() -> PersistenceSnapshot {
    let mut state = PresetState::default();
    let group = state.group_mut(GROUP);
    group.live_manual.window_session = Some(WindowSession {
        claim: Some(WindowOrder {
            preset: group.active_manual.clone(),
            entered: 1,
        }),
        kept_windows: Some(Vec::new()),
        ..Default::default()
    });
    let tab = ChartTabSpec::new(GROUP.into(), 3, ChartBucket::Shared);
    let mut copy = tab.clone();
    copy.host = "ChartTabs~copy".into();
    copy.tab = "local".into();
    PersistenceSnapshot::empty()
        .with_presets(state)
        .with_classic(DockMap::new(), Vec::new())
        .with_charts(vec![tab, copy])
        .after_switch(true)
}

/// A failed stage must not leave the former workspace with the new Lite layout and Detects view.
#[test]
fn a_rejected_desktop_preserves_both_controls_until_retry() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_rejected_desktop_preserves_both_controls_until_retry"
        ),
        || {
            assert!(PresetState::default().save());
            assert!(layout(140.).save());
            assert!(detects_file(220).save());
            let files = [
                paths::presets_state_path(),
                paths::layout_path(),
                paths::detects_view_path(),
            ];
            let snapshot = || {
                files
                    .iter()
                    .map(|p| fs::read(p).unwrap())
                    .collect::<Vec<_>>()
            };
            let before = snapshot();
            let change = || {
                transition()
                    .with_layout(layout(210.))
                    .with_detects(detects_file(320))
            };
            let busy = paths::chart_hosts_path();
            fs::create_dir(&busy).unwrap();
            let mut writer = PersistenceCoordinator::start();
            assert!(writer.dispatch(change()));
            let failed = writer.finish_pending().unwrap().failed();
            assert_eq!(snapshot(), before);
            assert!(failed.desktop && failed.layout && failed.detects);
            fs::remove_dir(&busy).unwrap();
            assert_eq!(writer.shutdown(change()).failed(), Default::default());
            let after = snapshot();
            assert!(after.iter().zip(before).all(|(a, b)| *a != b));
            assert_eq!(
                WindowLayout::load(moon_core::config::ProfileAge::Established)
                    .auto_workspace_rail_width,
                Some(210.)
            );
            assert_eq!(DetectViewFile::load().group(GROUP).medium.w, 320);
        },
    );
}

/// A parse failure protects only its corrupt file. The serial lane and final flush still work.
#[test]
fn a_sealed_member_preserves_its_bytes_and_commits_the_rest() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_sealed_member_preserves_its_bytes_and_commits_the_rest"
        ),
        || {
            assert!(PresetState::default().save());
            let first = fs::read(paths::presets_state_path()).unwrap();
            let bad = paths::charts_path();
            fs::write(&bad, b"[truncated").unwrap();
            assert!(chart_persist::load_all().is_empty());
            assert!(moon_core::config::is_sealed(&bad));
            let mut writer = PersistenceCoordinator::start();
            assert!(writer.dispatch(transition()));
            let ack = writer.finish_pending().unwrap();
            assert_eq!(ack.failed(), Default::default());
            assert!(!ack.retry_install);
            assert_ne!(fs::read(paths::presets_state_path()).unwrap(), first);
            assert!(paths::chart_hosts_path().is_file());
            assert!(paths::docks_path().is_file());
            assert!(paths::detached_path().is_file());
            assert_eq!(writer.shutdown(transition()).failed(), Default::default());
            assert_eq!(fs::read(&bad).unwrap(), b"[truncated");
            assert!(!paths::preset_commit_path().exists());
        },
    );
}

/// The serial writer must not report a partially successful desktop. Even its fallback must
/// leave the former detached panel, Main chart and journal intact.
#[test]
fn a_busy_chart_copy_rejects_the_whole_desktop_on_flush_and_quit() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_busy_chart_copy_rejects_the_whole_desktop_on_flush_and_quit"
        ),
        || {
            assert!(PresetState::default().save());
            let paths = [
                paths::presets_state_path(),
                paths::docks_path(),
                paths::detached_path(),
                paths::charts_path(),
            ];
            let old = DetachedSpec::new(GROUP.into(), "Orders".into());
            assert!(crate::persistence::window_state_persist::save_all(
                &DockMap::new(),
                &[old]
            ));
            assert!(chart_persist::save_all(&[ChartTabSpec::new(
                GROUP.into(),
                9,
                ChartBucket::Shared
            )]));
            let capture = || {
                paths
                    .iter()
                    .map(|p| fs::read(p).unwrap())
                    .collect::<Vec<_>>()
            };
            let before = capture();
            let busy = paths::chart_hosts_path();
            fs::create_dir(&busy).unwrap();
            let mut writer = PersistenceCoordinator::start();
            assert!(writer.dispatch(transition()));
            let ack = writer.finish_pending().unwrap();
            assert_eq!(capture(), before, "live switch partially installed");
            assert!(ack.failed().presets && ack.failed().classic && ack.failed().charts);
            let failed = writer.shutdown(transition()).failed();
            assert_eq!(capture(), before, "quit fallback partially installed");
            assert!(failed.presets && failed.classic && failed.charts);
            fs::remove_dir(&busy).unwrap();
            let mut writer = PersistenceCoordinator::start();
            assert_eq!(writer.shutdown(transition()).failed(), Default::default());
            let saved = chart_persist::load_all();
            assert_eq!(saved.len(), 2);
            assert!(saved.iter().all(|s| s.num == 3));
            assert!(crate::window::detached::load_all().is_empty());
            assert_ne!(capture()[0], before[0]);
        },
    );
}

/// A draft written just after leaving the last managed preset still owes its original windows.
/// This is the one edge that has no claim left from which to infer the transaction.
#[test]
fn a_draft_on_the_last_exit_cannot_write_the_journal_alone() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::a_draft_on_the_last_exit_cannot_write_the_journal_alone"
        ),
        1,
        |backend, cx| {
            let mut writer = PersistenceCoordinator::start();
            let b = backend.read(cx);
            assert!(b.presets.save());
            let before = fs::read(paths::presets_state_path()).unwrap();
            let busy = paths::detached_path();
            fs::create_dir(&busy).unwrap();
            backend.update(cx, |b, _| {
                b.preset_windows.files_dirty = true;
                b.presets.group_mut(GROUP).pending_manual_apply = true;
                b.detached
                    .push(DetachedSpec::new(GROUP.into(), "Orders".into()));
                assert!(writer.queue_live_draft(b));
            });
            writer.finish_pending();
            assert!(writer.take_draft_failure());
            assert_eq!(fs::read(paths::presets_state_path()).unwrap(), before);
            fs::remove_dir(&busy).unwrap();
            assert!(writer.queue_live_draft(backend.read(cx)));
            writer.finish_pending();
            assert!(!writer.take_draft_failure());
            assert_eq!(crate::window::detached::load_all()[0].panel, "Orders");
            assert_ne!(fs::read(paths::presets_state_path()).unwrap(), before);
        },
    );
}
