//! What a settings save does to windows and chart persistence.
//!
//! A synthetic desk stands in for the real workspace: three groups, five cores, and a chart tab of
//! every kind — dedicated, shared, named bundle, custom multi-market, and one with a compare
//! anchor. Each test edits the server set the way the Settings window does and asserts the two
//! things the user actually sees: whether their chart tabs survive (a window rebuild wipes every
//! ordinary tab, since only Main's settings and detached tabs come back from `charts.json`), and
//! what is left in persistence afterwards.

// NOT `use super::*`: the parent imports `gpui::*`, whose `test` macro shadows `#[test]`.
use super::{core_delta, prune_orphaned_chart_specs};
use crate::persistence::chart_persist::ChartTabSpec;
use moon_core::config::{ChartBucket, ServerConfig};

/// Rebuilding Connections must retire native children before replacing their parent.
#[test]
fn rebuilt_group_owns_a_fresh_preset_host() {
    use crate::shell::presets::tests::windows;
    windows::run(
        concat!(module_path!(), "::rebuilt_group_owns_a_fresh_preset_host"),
        |t| {
            let old = windows::before_rebuild(t);
            t.cx.update(|app| {
                super::SettingsView::rebuild_with(
                    &t.backend,
                    &Default::default(),
                    false,
                    app,
                    crate::window::group_window::spawn_group_window,
                );
            });
            windows::after_rebuild(t, old);
        },
    );
}

/// Rebuilding the registry must leave an unsaved New preset available to the replacement shell.
#[test]
fn settings_rebuild_releases_the_old_draft_owner_and_allows_resume() {
    use crate::{
        shell::{Shell, editor::session},
        test_support::fixtures,
    };
    use gpui::{AnyWindowHandle, AppContext as _};
    use moon_core::config::presets::PresetId;
    const GROUP: &str = "UNIT_01";
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::settings_rebuild_releases_the_old_draft_owner_and_allows_resume"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                app.update(|cx| {
                    crate::persistence::dock_persist::register_panels(cx, backend.clone(), 0.)
                });
                backend.update(&mut app, |b, _| {
                    b.presets.group_mut(GROUP).active_manual = PresetId::builtin("scalping");
                    b.presets_writable = true;
                    b.persist_allowed = true;
                });
                let open = |cx: &mut gpui::App,
                            b: &gpui::Entity<crate::Backend>,
                            group: String,
                            _: f32,
                            _: bool| {
                    let window = cx
                        .open_window(Default::default(), |w, c| {
                            let shell = c.new(|c| {
                                Shell::new(
                                    b.clone(),
                                    group.clone(),
                                    None,
                                    0.,
                                    Default::default(),
                                    w,
                                    c,
                                )
                            });
                            c.new(|c| moon_ui::Root::new(shell, w, c))
                        })
                        .unwrap();
                    b.update(cx, |b, _| {
                        b.opening_group_windows.remove(&group);
                        b.group_windows.insert(group, window);
                    });
                };
                let enter = |cx: &mut gpui::App, entry| {
                    let window = backend.read(cx).group_windows[GROUP];
                    let shell = window
                        .read(cx)
                        .unwrap()
                        .view()
                        .clone()
                        .downcast::<Shell>()
                        .ok()
                        .unwrap();
                    AnyWindowHandle::from(window)
                        .update(cx, |_, w, c| {
                            shell.update(c, |s, c| session::open(s, entry, w, c))
                        })
                        .unwrap();
                };
                app.update(|cx| open(cx, &backend, GROUP.into(), 0., true));
                app.run_until_parked();
                app.update(|cx| enter(cx, session::Entry::New { empty: true }));
                let draft = backend.read_with(&app, |b, _| b.presets.drafts.open[GROUP].clone());
                app.update(|cx| {
                    super::SettingsView::rebuild_with(&backend, &Default::default(), true, cx, open)
                });
                app.run_until_parked();
                backend.read_with(&app, |b, _| {
                    assert!(b.presets.drafts.open.is_empty());
                    assert!(b.presets.drafts.get(&draft.0, draft.1).is_some());
                });
                app.update(|cx| enter(cx, session::Entry::Resume));
                backend.update(&mut app, |b, _| {
                    assert_eq!(b.presets.drafts.open[GROUP], draft);
                    b.finish_pending_persistence();
                });
                app.quit();
            })
        },
    );
}

/// A completed write awaiting its UI callback must respect removal and moves even on quit.
#[test]
fn settings_prunes_copied_comparisons_before_late_publication() {
    use crate::{
        persistence::{chart_persist, coordinator::PersistenceSnapshot, preset_commit::Commit},
        test_support::fixtures,
    };
    use moon_core::config::presets::PresetMode;
    use std::sync::Arc;
    const GROUP: &str = "UNIT_01";
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::settings_prunes_copied_comparisons_before_late_publication"
        ),
        3,
        |backend, app| {
            let delta = backend.update(app, |b, _| {
                let mut copy = ChartTabSpec::new(GROUP.into(), 100_002, ChartBucket::Shared);
                copy.host = "ChartTabs~copy".into();
                copy.custom_coins = Some(vec![
                    (1, "XALPHAUSDT".into()),
                    (2, "XBETAUSDT".into()),
                    (3, "XGAMMAUSDT".into()),
                ]);
                copy.compare_anchor = Some((2, "XBETAUSDT".into()));
                copy.compare_orderbook_only = true;
                let mut empty = copy.clone();
                empty.num += 1;
                empty.custom_coins = Some(vec![(3, "XGAMMAUSDT".into())]);
                let commit = Commit {
                    base: Arc::new(b.presets.clone()),
                    group: GROUP.into(),
                    mode: PresetMode::Manual,
                    manual_peers: Default::default(),
                    journal: b.presets.clone(),
                    definition: None,
                    expected: None,
                    charts: Some(vec![copy, empty]),
                    desktop: None,
                    first_copy: 0,
                    completed: None,
                };
                let _reply = b
                    .persistence
                    .borrow_mut()
                    .commit(Arc::new(commit))
                    .expect("queued");
                b.finish_pending_persistence();
                assert_eq!(chart_persist::load_all().len(), 2);
                let before = b.config.servers.clone();
                b.config.servers[1].group = "UNIT_02".into();
                b.config.servers.pop();
                core_delta(&before, &b.config.servers)
            });
            super::SettingsView::rebuild_with(&backend, &delta, false, app, |_, _, _, _, _| {});
            backend.update(app, |b, _| {
                assert!(b.persistence.borrow().committing());
                let ack = b
                    .persistence
                    .borrow_mut()
                    .shutdown(PersistenceSnapshot::empty().with_charts(b.chart_specs.clone()));
                assert!(ack.succeeded.charts);
            });
            let charts = chart_persist::load_all();
            assert_eq!(charts.len(), 1);
            assert_eq!(charts[0].custom_coins, Some(vec![(1, "XALPHAUSDT".into())]));
            assert!(charts[0].compare_anchor.is_none() && !charts[0].compare_orderbook_only);
        },
    );
}

/// Keep the old strip alive until Settings has registered the replacement window.
/// A late handover would give the replacement orphaned charts or windowless stacks.
#[test]
fn rebuild_restores_only_surviving_chart_windows() {
    use crate::{persistence::chart_persist::WinGeom, test_support::fixtures};
    use gpui::AppContext as _;
    use moon_core::config::presets::sections::chart_tabs::TabKind;
    const GROUP: &str = "UNIT_01";
    /// Skip the native Win32 frame and keep actual strip and detached window lifetimes.
    fn open(
        cx: &mut gpui::App,
        backend: &gpui::Entity<crate::Backend>,
        group: String,
        _: f32,
        initial: bool,
    ) {
        let focus = initial.then(|| (2, "XBETAUSDT".to_owned()));
        let window = cx
            .open_window(Default::default(), |w, c| {
                let strip = c.new(|c| {
                    crate::chart_tabs::ChartTabs::new(
                        backend.clone(),
                        group.clone(),
                        focus,
                        0.,
                        Default::default(),
                        w,
                        c,
                    )
                });
                c.new(|c| moon_ui::Root::new(strip, w, c))
            })
            .unwrap();
        backend.update(cx, |b, _| {
            b.opening_group_windows.remove(&group);
            b.group_windows.insert(group, window);
        });
    }
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::rebuild_restores_only_surviving_chart_windows"
        ),
        || {
            fixtures::on_visual_stack(|| {
                for change in ["delete", "move", "split"] {
                    let mut app = fixtures::visual_app();
                    app.update(moon_ui::init);
                    let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                    let geom = WinGeom {
                        x: 10,
                        y: 20,
                        w: 720,
                        h: 540,
                        maximized: false,
                        fullscreen: false,
                        display_uuid: None,
                    };
                    let mut add = ChartTabSpec::new(GROUP.into(), 7, ChartBucket::Shared);
                    add.detached = Some(geom);
                    let mut set = ChartTabSpec::new(GROUP.into(), 100_001, ChartBucket::Shared);
                    set.detached = Some(geom);
                    let mut coins = vec![(1, "XALPHAUSDT".to_owned()), (2, "XBETAUSDT".to_owned())];
                    set.custom_coins = Some(coins.clone());
                    backend.update(&mut app, |b, _| {
                        b.config.charts_split_by_core = false;
                        b.chart_specs = vec![add, set];
                    });
                    app.update(|cx| open(cx, &backend, GROUP.into(), 0., true));
                    app.run_until_parked();
                    let old = backend.read_with(&app, |b, _| {
                        assert_eq!(b.detached_chart_windows.len(), 2);
                        b.preset_charts[GROUP].upgrade().unwrap()
                    });
                    let delta = backend.update(&mut app, |b, _| {
                        let before = b.config.servers.clone();
                        match change {
                            "delete" => {
                                b.config.servers.pop();
                            }
                            "move" => b.config.servers[1].group = "UNIT_02".into(),
                            _ => b.config.charts_split_by_core = true,
                        }
                        core_delta(&before, &b.config.servers)
                    });
                    let split = change == "split";
                    app.update(|c| {
                        super::SettingsView::rebuild_with(&backend, &delta, split, c, open)
                    });
                    app.update(|_| drop(old));
                    app.run_until_parked();
                    if !split {
                        coins.pop();
                    }
                    backend.read_with(&app, |b, c| {
                        assert_eq!(
                            b.detached_chart_windows.len(),
                            if split { 0 } else { 2 },
                            "{change}"
                        );
                        let strip = b.preset_charts[GROUP].upgrade().unwrap();
                        assert!(b.main_open_markets(GROUP).is_empty(), "{change}");
                        let kinds = strip.read(c).preset_kinds(c);
                        assert_eq!(kinds.contains(&TabKind::Custom), split, "{change}");
                        let set = b.chart_specs.iter().find(|s| s.num == 100_001).unwrap();
                        assert_eq!(set.custom_coins.as_ref(), Some(&coins), "{change}");
                        assert!(
                            b.chart_specs
                                .iter()
                                .filter(|s| matches!(s.num, 7 | 100_001))
                                .all(|s| s.detached.is_some() != split)
                        );
                    });
                    app.executor()
                        .advance_clock(std::time::Duration::from_secs(6));
                    app.run_until_parked();
                    app.quit();
                }
            });
        },
    );
}

/// Regression tripwire: restoring the Save-triggered dispatch would change a shared station without an explicit action.
#[test]
fn saving_connections_never_dispatches_station_work() {
    let source = include_str!("../apply.rs");
    let save = source
        .split("    pub(super) fn save(")
        .nth(1)
        .unwrap()
        .split("    fn apply_settings(")
        .next()
        .unwrap();
    for forbidden in [
        "backend::station",
        "station_start",
        "station_begin",
        "Job::",
    ] {
        assert!(!save.contains(forbidden), "Save contains {forbidden}");
    }
    assert!(!include_str!("../../backend/station.rs").contains("fn station_cores_changed"));
}

/// One core of the synthetic desk.
fn core(uid: u64, group: &str, bundle: &str) -> ServerConfig {
    ServerConfig {
        uid,
        id: uid,
        group: group.to_string(),
        chart_bundle: bundle.to_string(),
        ..crate::test_support::fixtures::app_config(1)
            .servers
            .remove(0)
    }
}

/// The desk before any edit: G1 holds cores 1 and 2 (2 lives in the "scalp" bundle), G2 holds 3
/// and 4, G3 holds 5.
fn desk() -> Vec<ServerConfig> {
    vec![
        core(1, "G1", ""),
        core(2, "G1", "scalp"),
        core(3, "G2", ""),
        core(4, "G2", "scalp"),
        core(5, "G3", ""),
    ]
}

/// Chart tabs spread across that desk, one of every kind that persistence can hold.
fn chart_tabs() -> Vec<ChartTabSpec> {
    let mut main_g1 = ChartTabSpec::new("G1".to_string(), 0, ChartBucket::Shared);
    main_g1.scale = Some(1.5);
    let dedicated_1 = ChartTabSpec::new("G1".to_string(), 1, ChartBucket::Core(1));
    let dedicated_2 = ChartTabSpec::new("G1".to_string(), 2, ChartBucket::Core(2));
    let bundle_g1 = ChartTabSpec::new("G1".to_string(), 3, ChartBucket::Bundle("scalp".into()));
    let mut custom_g1 = ChartTabSpec::new("G1".to_string(), 100_000, ChartBucket::Shared);
    custom_g1.custom_coins = Some(vec![
        (1, "BTCUSDT".to_string()),
        (2, "ETHUSDT".to_string()),
        (5, "SOLUSDT".to_string()),
    ]);
    custom_g1.compare_anchor = Some((2, "ETHUSDT".to_string()));
    custom_g1.compare_orderbook_only = true;
    let dedicated_3 = ChartTabSpec::new("G2".to_string(), 1, ChartBucket::Core(3));
    let shared_g2 = ChartTabSpec::new("G2".to_string(), 2, ChartBucket::Shared);
    let dedicated_5 = ChartTabSpec::new("G3".to_string(), 1, ChartBucket::Core(5));
    vec![
        main_g1,
        dedicated_1,
        dedicated_2,
        bundle_g1,
        custom_g1,
        dedicated_3,
        shared_g2,
        dedicated_5,
    ]
}

/// Tab identities surviving a prune, as `(group, num)`.
fn surviving(specs: &[ChartTabSpec]) -> Vec<(String, u32)> {
    specs
        .iter()
        .map(|s| (s.group.clone(), s.num))
        .collect::<Vec<_>>()
}

/// Adding a server — the operation this whole path exists for — must not rebuild the windows, so
/// no chart tab is lost. Regression target: the old bundle signature compared whole vectors, so a
/// longer vector read as a bundle change and every addition wiped the tabs.
#[test]
fn adding_a_server_keeps_every_window_and_chart_tab() {
    let before = desk();
    let mut into_existing_group = before.clone();
    into_existing_group.push(core(6, "G2", ""));
    let mut into_new_group = before.clone();
    into_new_group.push(core(7, "G4", ""));
    let mut into_existing_bundle = before.clone();
    into_existing_bundle.push(core(8, "G1", "scalp"));

    for after in [into_existing_group, into_new_group, into_existing_bundle] {
        let delta = core_delta(&before, &after);
        assert_eq!(delta.added.len(), 1);
        assert!(delta.removed.is_empty());
        assert!(delta.moved.is_empty());
        assert!(delta.rebundled.is_empty());
        assert!(
            !delta.needs_window_rebuild(false),
            "adding a server must not rebuild windows: {delta:?}"
        );
        // The windows survive, so their tabs do; persistence must be untouched as well.
        let mut specs = chart_tabs();
        let before_tabs = surviving(&specs);
        assert!(!prune_orphaned_chart_specs(
            &mut specs,
            &delta.moved,
            &delta.removed
        ));
        assert_eq!(surviving(&specs), before_tabs);
        assert!(specs.iter().all(|s| {
            s.custom_coins
                .as_ref()
                .is_none_or(|coins| coins.len() == 3 && s.compare_anchor.is_some())
        }));
    }
}

/// Removing a server MUST rebuild: `ChartTabs::ingest` only appends stacks for live sessions and
/// never retires one, so the departed core's tab would keep a dead `CoreId` in the live window.
#[test]
fn removing_a_server_rebuilds_and_sweeps_only_its_own_charts() {
    let before = desk();
    let after: Vec<ServerConfig> = before.iter().filter(|c| c.uid != 2).cloned().collect();

    let delta = core_delta(&before, &after);
    assert_eq!(delta.removed, vec![2]);
    assert!(delta.needs_window_rebuild(false));

    let mut specs = chart_tabs();
    // A removal is group-agnostic, unlike a move: the SAME core's tab under a different group must
    // go too. Without this record the test would pass for an implementation that ANDed `removed`
    // with a group match.
    specs.push(ChartTabSpec::new("G3".to_string(), 9, ChartBucket::Core(2)));
    assert!(prune_orphaned_chart_specs(
        &mut specs,
        &delta.moved,
        &delta.removed
    ));

    // Both of core 2's dedicated tabs are gone, in G1 and in G3; every other tab survives. The
    // "scalp" bundle tab of G1 stays even though core 2 was its only G1 member — a bundle spec is
    // keyed by name, not by core (see `removing_a_bundles_last_core_leaves_the_bundle_tab`).
    assert_eq!(
        surviving(&specs),
        vec![
            ("G1".to_string(), 0),
            ("G1".to_string(), 1),
            ("G1".to_string(), 3),
            ("G1".to_string(), 100_000),
            ("G2".to_string(), 1),
            ("G2".to_string(), 2),
            ("G3".to_string(), 1),
        ]
    );
    // The custom tab keeps the coins of the cores that remain, and loses its anchor on core 2.
    let custom = specs
        .iter()
        .find(|s| s.num == 100_000)
        .expect("custom tab survives");
    assert_eq!(
        custom.custom_coins.as_deref(),
        Some([(1, "BTCUSDT".to_string()), (5, "SOLUSDT".to_string())].as_slice())
    );
    assert_eq!(custom.compare_anchor, None);
    // Comparison mode goes with the anchor: a tab left comparing against nothing is not a state
    // the chart can render.
    assert!(!custom.compare_orderbook_only);
}

/// Removing the last core of a bundle leaves the bundle tab behind — it is keyed by name, not by
/// core, and nothing in the prune claims otherwise. Documented so the empty tab is a known state
/// rather than a surprise.
#[test]
fn removing_a_bundles_last_core_leaves_the_bundle_tab() {
    let before = desk();
    let after: Vec<ServerConfig> = before
        .iter()
        .filter(|c| c.chart_bundle != "scalp")
        .cloned()
        .collect();

    let delta = core_delta(&before, &after);
    assert_eq!(delta.removed, vec![2, 4]);

    let mut specs = chart_tabs();
    let bundle_tabs = |specs: &[ChartTabSpec]| {
        specs
            .iter()
            .filter(|s| matches!(s.bucket(), ChartBucket::Bundle(name) if name == "scalp"))
            .count()
    };
    assert_eq!(bundle_tabs(&specs), 1);
    prune_orphaned_chart_specs(&mut specs, &delta.moved, &delta.removed);
    assert_eq!(
        bundle_tabs(&specs),
        1,
        "a bundle tab is keyed by name, so it outlives every core that fed it — the tab opens empty
         instead of disappearing, and only the user can remove it"
    );
}

/// Moving a core between groups rebuilds, and the prune must follow the core out of its OLD group
/// only — the same core's records under other groups are none of its business.
#[test]
fn moving_a_core_sweeps_the_old_group_and_spares_the_new_one() {
    let before = desk();
    let after: Vec<ServerConfig> = before
        .iter()
        .map(|c| {
            if c.uid == 1 {
                core(1, "G2", "")
            } else {
                c.clone()
            }
        })
        .collect();

    let delta = core_delta(&before, &after);
    assert_eq!(delta.moved, vec![(1, "G1".to_string())]);
    assert!(delta.removed.is_empty());
    assert!(delta.needs_window_rebuild(false));

    let mut specs = chart_tabs();
    // A tab core 1 already owns in its NEW group must survive the move.
    specs.push(ChartTabSpec::new("G2".to_string(), 3, ChartBucket::Core(1)));
    prune_orphaned_chart_specs(&mut specs, &delta.moved, &delta.removed);

    assert!(
        !specs
            .iter()
            .any(|s| s.group == "G1" && matches!(s.bucket(), ChartBucket::Core(1))),
        "core 1's tab in the group it left is swept"
    );
    assert!(
        specs
            .iter()
            .any(|s| s.group == "G2" && matches!(s.bucket(), ChartBucket::Core(1))),
        "core 1's tab in the group it joined is kept"
    );
    let custom = specs
        .iter()
        .find(|s| s.num == 100_000)
        .expect("custom tab survives");
    assert_eq!(
        custom.custom_coins.as_deref(),
        Some([(2, "ETHUSDT".to_string()), (5, "SOLUSDT".to_string())].as_slice()),
        "the moved core's coin leaves the old group's custom tab"
    );
}

/// Retargeting a core's bundle rebuilds: bucket keys change and `chart_tabs_sig` does not hash the
/// bundle, so a live window would keep composing the old tabs. Nothing is pruned — no core left a
/// group and none disappeared.
#[test]
fn rebundling_a_core_rebuilds_without_dropping_specs() {
    let before = desk();
    let after: Vec<ServerConfig> = before
        .iter()
        .map(|c| {
            if c.uid == 1 {
                core(1, "G1", "scalp")
            } else {
                c.clone()
            }
        })
        .collect();

    let delta = core_delta(&before, &after);
    assert_eq!(delta.rebundled, vec![1]);
    assert!(delta.needs_window_rebuild(false));

    let mut specs = chart_tabs();
    let before_tabs = surviving(&specs);
    assert!(!prune_orphaned_chart_specs(
        &mut specs,
        &delta.moved,
        &delta.removed
    ));
    assert_eq!(surviving(&specs), before_tabs);
}

/// Toggling split-by-core rebuilds on its own: every bucket key changes at once, with no server
/// edit to detect. This is the save that reaches the `!struct_changed` branch, since neither split
/// mode nor a bundle is part of `AppConfig::structural_sig`.
#[test]
fn toggling_split_rebuilds_on_its_own() {
    let before = desk();
    let delta = core_delta(&before, &before);
    assert_eq!(delta, Default::default());
    assert!(!delta.needs_window_rebuild(false));
    assert!(delta.needs_window_rebuild(true));

    // Nothing left a group and nothing vanished, so the rebuild must not prune persistence: the
    // tabs are recomposed under new bucket keys, not deleted.
    let mut specs = chart_tabs();
    let before_tabs = surviving(&specs);
    assert!(!prune_orphaned_chart_specs(&mut specs, &[], &[]));
    assert_eq!(surviving(&specs), before_tabs);
}

/// Renaming a group is a move for every core in it. Its CORE-bound persistence goes with it; the
/// group-bound records (Main, Shared, Bundle) keep the old name and are simply never addressed
/// again — nothing prunes them, and the renamed group's Main starts from defaults.
#[test]
fn renaming_a_group_moves_all_of_its_cores() {
    let before = desk();
    let after: Vec<ServerConfig> = before
        .iter()
        .map(|c| {
            if c.group == "G1" {
                core(c.uid, "Desk-1", &c.chart_bundle)
            } else {
                c.clone()
            }
        })
        .collect();

    let delta = core_delta(&before, &after);
    assert_eq!(
        delta.moved,
        vec![(1, "G1".to_string()), (2, "G1".to_string())]
    );

    let mut specs = chart_tabs();
    prune_orphaned_chart_specs(&mut specs, &delta.moved, &delta.removed);
    assert!(
        !specs
            .iter()
            .any(|s| s.group == "G1" && matches!(s.bucket(), ChartBucket::Core(_))),
        "dedicated tabs of the old group name are swept"
    );
    // Main and the shared tab keep the old group name: they are not bound to any core, and the
    // group window for the new name simply starts from defaults.
    assert!(specs.iter().any(|s| s.group == "G1" && s.num == 0));
}

/// Catches a revert that leaves anything a Save would write: the reverted draft of a config reads
/// clean against that config, whatever the discarded draft held.
#[test]
fn reverted_draft_reads_clean_against_the_saved_config() {
    let saved = moon_core::config::AppConfig::load(None, false).expect("test config");
    let mut edited = saved.clone();
    edited.log_to_file = !edited.log_to_file;
    edited.theme.dark.bg[0] = edited.theme.dark.bg[0].wrapping_add(1);
    assert!(crate::settings::draft_dirty(&saved, &edited));

    let draft = super::reverted(&saved);
    assert!(!crate::settings::draft_dirty(&saved, &draft));
    assert_eq!(crate::settings::dirty_pages(&saved, &draft).len(), 0);
}

/// Catches a revert that clears the typed passwords but leaves a checkbox flipped (C1): with the
/// checkboxes back on what the file carries and the fields empty, neither block asks for anything,
/// while the flipped state before the revert did.
#[test]
fn a_reverted_checkbox_leaves_no_password_request() {
    use crate::settings::security::{Block, resolve};
    let empty = String::new;
    // A stored password unticked asks to remove it; ticked back by the revert, it asks nothing.
    assert_eq!(
        resolve(empty(), empty(), false, true, Block::Launch),
        Ok(Some(None))
    );
    assert_eq!(
        resolve(empty(), empty(), true, true, Block::Launch),
        Ok(None)
    );
    // No password stored and the box ticked is an error; unticked by the revert, nothing.
    assert!(resolve(empty(), empty(), true, false, Block::File).is_err());
    assert_eq!(
        resolve(empty(), empty(), false, false, Block::File),
        Ok(None)
    );
}

/// Catches unsaved work outside every page reading as a clean window (F1/F7): an edit only
/// `draft_dirty` sees (e.g. `chart_memory_percent`) makes the bar dirty, Save enabled and close
/// ask, with the generic sentence instead of an empty page list.
#[test]
fn unsaved_work_no_page_names_still_counts() {
    use super::close_body;
    use crate::settings::frame::{bar_dirty, has_unsaved};
    let _locale = crate::test_locale::force("ru");
    assert!(has_unsaved(true, false, false));
    assert!(!has_unsaved(false, false, false));
    assert!(
        has_unsaved(false, false, true),
        "a station draft counts too"
    );
    // The save bar reads the config part only: a station draft alone leaves it clean while the
    // close request still asks.
    assert!(!bar_dirty(false, false));
    assert!(has_unsaved(false, false, true));
    assert!(bar_dirty(true, false) && bar_dirty(false, true));
    assert_eq!(
        close_body(&[], true, false),
        rust_i18n::t!("settings.close.body_other").to_string()
    );
    assert_eq!(
        rust_i18n::t!("settings.close.body_other").to_string(),
        "Есть несохранённые изменения. Закрыть без сохранения?"
    );
    let body = close_body(&[], false, true);
    assert_eq!(
        body,
        rust_i18n::t!("settings.close.station_pending").to_string()
    );
}

/// Time the localized dirty-page body without a Backend entity.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_settings_close() {
    use super::close_body;
    let _locale = crate::test_locale::force("en");
    let pages = crate::settings::Tab::ALL;
    crate::test_support::bench::measure(
        "bench_s_settings_close stimulus=dirty_close_request pages=18 partial_(no_Backend_wiring)",
        7,
        || {
            let body = close_body(&pages, true, false);
            assert!(!body.is_empty());
            body
        },
    );
}

/// Remove the isolated fixture even if the benchmark child fails.
struct SettingsSaveFixture(std::path::PathBuf);

impl Drop for SettingsSaveFixture {
    /// Delete the temporary root after the child has exited.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Time repeated Settings candidate saves without changing the rest of the test executable's root.
#[test]
#[ignore = "bench: S-smooth"]
fn bench_s_settings_save() {
    const ROOT: &str = "MOON_TEST_SETTINGS_SAVE_ROOT";
    let Some(root) = std::env::var_os(ROOT) else {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "moonterminal-s-bench-settings-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&root).expect("temporary config root");
        let fixture = SettingsSaveFixture(root);
        let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "settings::apply::tests::bench_s_settings_save",
                "--ignored",
                "--nocapture",
            ])
            .env(ROOT, &fixture.0)
            .output()
            .expect("run isolated Settings benchmark");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("BENCH bench_s_settings_save "),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        print!("{stdout}");
        return;
    };
    // Path and save singletons belong only to the child, which runs no other tests.
    assert!(moon_core::config::paths::set_data_dir_override(root.into()));
    let saved = crate::test_support::fixtures::app_config(20);
    crate::test_support::bench::measure(
        "bench_s_settings_save stimulus=cold_candidate_save servers=20 partial_(no_Backend_apply)",
        3,
        || {
            let mut candidate = super::reverted(&saved);
            candidate.save().expect("temporary Settings save");
            assert_eq!(candidate.servers.len(), 20);
            candidate
        },
    );
}
