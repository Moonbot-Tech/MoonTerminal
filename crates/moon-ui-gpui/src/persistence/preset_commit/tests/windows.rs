//! A single durable stage protects every representation of the selected desktop.

use super::*;
use crate::{
    persistence::{auto_dock_persist, window_state_persist},
    window::detached::DetachedSpec,
};
use moon_core::config::presets::sections::windows::session::{WindowOrder, WindowSession};

/// Give every destination distinct before and after bytes, including both chart address spaces.
fn desktop() -> (Commit, Vec<PathBuf>) {
    let (mut commit, mut files) = example();
    let group = commit.journal.group_mut("UNIT_01");
    group.live_manual.window_session = Some(WindowSession {
        claim: Some(WindowOrder {
            preset: group.active_manual.clone(),
            entered: 2,
        }),
        kept_windows: Some(Vec::new()),
        ..Default::default()
    });
    let old = DetachedSpec::new("UNIT_01".into(), "Orders".into());
    assert!(window_state_persist::save_all(&DockMap::new(), &[old]));
    fs::write(paths::docks_path(), b"{ }").unwrap();
    let mut before = commit.charts.clone().unwrap();
    for spec in &mut before {
        spec.detached = Some(moon_core::config::layout::GeomRect {
            x: -300,
            y: 44,
            w: 800,
            h: 540,
            display_uuid: None,
            maximized: false,
            fullscreen: false,
        });
    }
    assert!(chart_persist::save_all(&before));
    let auto =
        serde_json::from_value(serde_json::json!({"center":{"kind":"panel","name":"ChartTabs"}}))
            .unwrap();
    commit.desktop = Some(Desktop {
        docks: DockMap::new(),
        detached: Vec::new(),
        auto: Some(auto),
        layout: None,
        detects: None,
    });
    files.extend([
        paths::docks_path(),
        paths::detached_path(),
        paths::auto_dock_path(),
    ]);
    (commit, files)
}

/// Preserve the unreadable original for diagnosis. Its marker cannot block every future edit.
#[test]
fn a_damaged_older_pair_is_set_aside_before_done() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_damaged_older_pair_is_set_aside_before_done"
        ),
        || {
            let (commit, _) = desktop();
            let pending = paths::window_state_pending_path();
            let prior = pending.with_extension("invalid");
            fs::write(&prior, b"prior").unwrap();
            fs::write(&pending, [0xff, b'{']).unwrap();
            commit.write().unwrap();
            assert!(!pending.exists());
            assert_eq!(fs::read(prior).unwrap(), b"prior");
            assert_eq!(
                fs::read(pending.with_extension("invalid.1")).unwrap(),
                [0xff, b'{']
            );
            assert!(window_state_persist::load_all().1.is_empty());
        },
    );
}

/// A sealed dock must survive Done. A later partial installation must restore all other files.
#[test]
fn a_partial_writable_desktop_remains_recoverable() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_partial_writable_desktop_remains_recoverable"
        ),
        || {
            let (commit, paths) = desktop();
            for path in [paths::docks_path(), paths::chart_hosts_path()] {
                fs::write(&path, b"damaged").unwrap();
                moon_core::config::preserve_unreadable_config(&path);
            }
            let before = snapshot(&paths);
            let stage = commit.prepare().unwrap();
            let files = stage.files().unwrap();
            assert!(files.iter().all(|f| !is_sealed(&f.path)));
            assert!(
                stage
                    .install(&files, |op| {
                        anyhow::ensure!(op != Step::Auto, "interrupted");
                        Ok(())
                    })
                    .is_err()
            );
            let profile = startup_with(|op| {
                anyhow::ensure!(op != Step::Detached, "busy");
                Ok(())
            })
            .expect("read-only recovery");
            assert_eq!(profile.desktop.unwrap().detached[0].panel, "Orders");
            assert_eq!(fs::read(paths::docks_path()).unwrap(), b"damaged");
            assert_eq!(fs::read(paths::chart_hosts_path()).unwrap(), b"damaged");
            assert_ne!(snapshot(&paths), before);
        },
    );
}

/// A blocked rollback still shows the matching controls from before the interrupted switch.
#[test]
fn a_control_rollback_never_mixes_the_predecessor_and_the_new_layout() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::a_control_rollback_never_mixes_the_predecessor_and_the_new_layout"
        ),
        || {
            use moon_core::config::{DetectViewCfg, DetectViewFile};
            let (mut commit, _) = desktop();
            let mut layout = WindowLayout::default();
            layout.auto_workspace_rail_width = Some(157.);
            assert!(layout.save());
            let mut controls = DetectViewFile::default();
            let mut view = DetectViewCfg::default();
            view.medium.w = 223;
            controls.set_group("UNIT_01", view);
            assert!(controls.save());
            view.medium.w = 313;
            controls.set_group("UNIT_01", view);
            layout.auto_workspace_rail_width = Some(202.);
            let desk = commit.desktop.as_mut().unwrap();
            desk.layout = Some(Box::new(layout));
            desk.detects = Some(controls);
            let stage = commit.prepare().unwrap();
            stage
                .install(&stage.files().unwrap(), |op| {
                    anyhow::ensure!(op != Step::Detects, "power loss");
                    Ok(())
                })
                .expect_err("interrupted");
            let profile = startup_with(|op| {
                anyhow::ensure!(op != Step::Layout, "busy");
                Ok(())
            })
            .expect("read-only startup");
            let desktop = profile.desktop.unwrap();
            assert_eq!(
                desktop.layout.unwrap().auto_workspace_rail_width,
                Some(157.)
            );
            assert_eq!(desktop.detects.unwrap().group("UNIT_01").medium.w, 223);
            assert!(is_sealed(&paths::layout_path()));
            assert!(is_sealed(&paths::detects_view_path()));
        },
    );
}

/// Stop immediately before and immediately after every replace, including both stage operations.
#[test]
fn desktop_crash_at_every_write_restores_exactly_one_complete_profile() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::desktop_crash_at_every_write_restores_exactly_one_complete_profile"
        ),
        || {
            let (commit, paths) = desktop();
            let stage = commit.prepare().unwrap();
            let before = snapshot(&paths);
            let mut writes = Vec::new();
            stage
                .install(&stage.files().unwrap(), |op| {
                    writes.push(op);
                    Ok(())
                })
                .unwrap();
            let after = snapshot(&paths);
            assert!(after.iter().zip(&before).all(|(a, b)| a != b));
            assert_eq!(writes.len(), paths.len() + 2);
            for step in [
                Step::Stage,
                Step::Definition,
                Step::Journal,
                Step::Docks,
                Step::Detached,
                Step::Auto,
                Step::Charts,
                Step::Hosts,
                Step::Remove,
            ] {
                let at = writes.iter().position(|op| *op == step).unwrap();
                for after_write in [false, true] {
                    for (file, original) in paths.iter().zip(&before) {
                        if let Some(data) = original {
                            fs::write(file, data).unwrap()
                        } else if file.exists() {
                            fs::remove_file(file).unwrap()
                        }
                    }
                    let stop = writes.get(at + usize::from(after_write));
                    let installed = stage.install(&stage.files().unwrap(), |op| {
                        anyhow::ensure!(Some(&op) != stop, "power loss");
                        Ok(())
                    });
                    assert_eq!(installed.is_err(), stop.is_some());
                    recover().unwrap();
                    recover().unwrap();
                    let complete = stop.is_none() || stop == Some(&Step::Remove);
                    assert_eq!(
                        snapshot(&paths),
                        if complete {
                            after.clone()
                        } else {
                            before.clone()
                        },
                        "{step:?} after={after_write}"
                    );
                    assert!(!paths::preset_commit_path().exists());
                    let (docks, detached) = window_state_persist::load_all();
                    assert!(docks.is_empty());
                    assert_eq!(detached.len(), usize::from(!complete));
                    let charts = chart_persist::load_all();
                    assert_eq!(charts.len(), 2);
                    assert!(charts.iter().all(|s| s.detached.is_some() != complete));
                    assert_eq!(
                        auto_dock_persist::load()
                            .into_startup_state()
                            .topology
                            .is_some(),
                        complete
                    );
                }
            }
        },
    );
}

/// Recovery can fail too. In that case the predecessor projection must include the dock pair.
#[test]
fn an_interrupted_desktop_rollback_boots_the_predecessors_together() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::an_interrupted_desktop_rollback_boots_the_predecessors_together"
        ),
        || {
            let (commit, _) = desktop();
            let stage = commit.prepare().unwrap();
            let result = stage.install(&stage.files().unwrap(), |op| {
                anyhow::ensure!(op != Step::Auto, "interrupted");
                Ok(())
            });
            assert!(result.is_err());
            let profile = startup_with(|op| {
                anyhow::ensure!(op != Step::Detached, "busy file");
                Ok(())
            })
            .expect("read-only startup");
            let desktop = profile.desktop.expect("former desktop");
            assert_eq!(desktop.detached.len(), 1);
            assert_eq!(desktop.detached[0].panel, "Orders");
            assert!(desktop.auto.is_none());
            assert_eq!(profile.charts.len(), 2);
            assert!(profile.charts.iter().all(|s| s.detached.is_some()));
            assert!(
                profile.presets.groups["UNIT_01"]
                    .live_manual
                    .window_session
                    .is_none()
            );
            for path in [
                paths::presets_state_path(),
                paths::detached_path(),
                paths::docks_path(),
                paths::auto_dock_path(),
            ] {
                assert!(is_sealed(&path), "{path:?}");
            }
        },
    );
}

/// An unresolved older Classic save must be finished first. Otherwise it can replay on top
/// of the complete desktop even though no preset stage remains on disk.
#[test]
fn an_older_classic_marker_cannot_replace_the_new_desktop() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::an_older_classic_marker_cannot_replace_the_new_desktop"
        ),
        || {
            let (commit, _) = desktop();
            let marker = paths::window_state_pending_path();
            let older = DetachedSpec::new("UNIT_01".into(), "Report".into());
            fs::write(
                &marker,
                serde_json::to_vec(&serde_json::json!({"docks":{},"detached":[older]})).unwrap(),
            )
            .unwrap();
            commit.write().unwrap();
            assert!(!marker.exists());
            assert!(window_state_persist::load_all().1.is_empty());
        },
    );
}
