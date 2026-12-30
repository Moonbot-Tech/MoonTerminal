//! Report-writer coordination and presentation mapping tests.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{ReportRevisionDecision, ReportRevisionGate, TickEdges, consume_report_commit};

/// A protected journal cannot become writable during this process. Do not retry its desktop.
#[test]
fn desktop_retries_a_transient_failure_but_not_a_sealed_journal() {
    use crate::persistence::coordinator::{PersistenceAck, PersistenceClasses};
    use crate::test_support::fixtures;
    use moon_core::config::{paths, preserve_unreadable_config};
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::desktop_retries_a_transient_failure_but_not_a_sealed_journal"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, _| {
                let fail = PersistenceAck {
                    retry_install: true,
                    classes: PersistenceClasses {
                        desktop: true,
                        presets: true,
                        ..Default::default()
                    },
                    succeeded: Default::default(),
                };
                for sealed in [false, true] {
                    b.preset_windows.files_dirty = false;
                    b.presets_dirty = false;
                    b.preset_switch_pending = false;
                    if sealed {
                        preserve_unreadable_config(&paths::presets_state_path());
                    }
                    super::apply_persistence_ack(b, fail);
                    assert_eq!(b.preset_windows.files_dirty, !sealed);
                    assert_eq!(b.presets_dirty, !sealed);
                    assert_eq!(b.preset_switch_pending, !sealed);
                }
            });
        },
    );
}

/// Catches `startup.rs:moon_theme_config_for_presentation` putting the UI scale back into MoonUI's
/// token multipliers, or dropping the design's fixed tier and text delta: the scale must travel
/// as the window content zoom alone, or every window would scale twice.
#[test]
fn presentation_installs_the_scale_as_window_zoom_only() {
    use moon_core::config::UiThemeMode;
    use moon_ui::MoonSize;

    for mode in [
        UiThemeMode::Dark,
        UiThemeMode::Graphite,
        UiThemeMode::Obsidian,
        UiThemeMode::Light,
    ] {
        let theme = super::moon_theme_config_for_presentation(mode, 1.5);
        for scale in [theme.dark.scale, theme.light.scale] {
            assert_eq!(scale.zoom, 1.5);
            assert_eq!(scale.ui, 1.0);
            assert_eq!(scale.font, 1.0);
            assert_eq!(scale.font_delta, 3.0);
            assert_eq!(scale.tier, MoonSize::Sm);
        }
    }
}

/// Catches bypassing MoonUI's zoom guard: an invalid stored scale must fall back to 1.0 on both
/// palettes rather than reach the windows.
#[test]
fn presentation_rejects_non_finite_and_non_positive_scales() {
    use moon_core::config::UiThemeMode;

    for zoom in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -1.0] {
        let theme = super::moon_theme_config_for_presentation(UiThemeMode::Dark, zoom);
        for scale in [theme.dark.scale, theme.light.scale] {
            assert_eq!(scale.zoom, 1.0);
        }
    }
}

/// Catches `startup.rs:moon_theme_config_for_mode` installing a palette on the other side from
/// the one its mode names. The chart picks its colour table from the MODE, while the order lines
/// drawn over it follow the measured palette (`panels/chart/render.rs`); the two agree only while
/// every mode's installed palette measures the way `UiThemeMode::is_light` answers. A mismatch
/// would draw light-set lines over a dark-set chart with nothing else red.
#[test]
fn every_mode_installs_a_palette_on_the_side_it_names() {
    use moon_core::config::UiThemeMode;
    use moon_ui::MoonTheme;

    for (mode, light) in [
        (UiThemeMode::Dark, false),
        (UiThemeMode::Graphite, false),
        (UiThemeMode::Obsidian, false),
        (UiThemeMode::DarkExperimental, false),
        (UiThemeMode::Light, true),
        (UiThemeMode::LightExperimental, true),
    ] {
        let theme = MoonTheme::from_config(super::moon_theme_config_for_mode(mode));
        assert_eq!(theme.palette.is_light(), light, "{mode:?}");
    }
}

/// Build data and valuation edges without a startup recovery notice.
///
/// Args:
///     immediate_report: Live report data committed.
///     background_report: Historical catch-up data committed.
///     valuation: The valuation worker published committed values.
///     valuation_status: Published valuation health changed shape.
///
/// Returns:
///     Edges for one coordination tick.
fn edges(
    immediate_report: bool,
    background_report: bool,
    valuation: bool,
    valuation_status: bool,
) -> TickEdges {
    TickEdges {
        immediate_report,
        background_report,
        valuation,
        valuation_status,
        recovery_notice: false,
        exit_archive: false,
    }
}

/// `startup.rs:consume_report_commit` must invoke the dedicated report-revision notification for
/// a set edge; removing that call leaves an open Analytics window stale until an unrelated UI wake.
#[test]
fn committed_report_edge_notifies_once() {
    let dirty = AtomicBool::new(true);
    let notifications = Cell::new(0);

    consume_report_commit(Some(&dirty), || {
        notifications.set(notifications.get() + 1);
    });
    consume_report_commit(Some(&dirty), || {
        notifications.set(notifications.get() + 1);
    });

    assert_eq!(notifications.get(), 1);
    assert!(!dirty.load(Ordering::Acquire));
}

/// `startup.rs:ReportRevisionGate::observe` must retain a valuation-only edge until its one-minute
/// boundary; publishing every observed edge recreates the terminal-wide Analytics stutter, while
/// clearing the pending bit before the boundary loses the final historical valuation refresh.
#[test]
fn valuation_revision_is_coalesced_and_published_at_the_boundary() {
    let start = Instant::now();
    let mut gate = ReportRevisionGate::new(start);

    assert_eq!(
        gate.observe(
            edges(false, false, true, false),
            start + Duration::from_secs(1)
        ),
        ReportRevisionDecision::default()
    );
    assert_eq!(
        gate.observe(
            edges(false, false, true, false),
            start + Duration::from_secs(59)
        ),
        ReportRevisionDecision::default()
    );
    assert_eq!(
        gate.observe(
            edges(false, false, false, false),
            start + Duration::from_secs(60)
        ),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: false,
        }
    );

    assert_eq!(
        gate.observe(
            edges(false, false, true, false),
            start + Duration::from_secs(61)
        ),
        ReportRevisionDecision::default()
    );
    assert_eq!(
        gate.observe(
            edges(false, false, false, false),
            start + Duration::from_secs(120)
        ),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: false,
        }
    );
}
/// A desktop chart must have its transport before boot restores any windows.
#[test]
fn boot_installs_the_chart_station_before_restoring_windows() {
    let source = include_str!("boot.rs")
        .split_whitespace()
        .collect::<String>();
    let installed = source.find("worker::set_chart_station(crate::backend::station::known_cached,crate::trade_window::station_tape,")
        .expect("desktop chart station transport");
    assert!(installed < source.find("letBootInput{").expect("boot inputs"));
}

/// `startup.rs:ReportRevisionGate::observe` must prioritize a report edge over pending valuation
/// work; removing this branch delays live trades, omits `valuation.wake()`, or emits a duplicate
/// valuation notification one interval after the report already covered its generation.
#[test]
fn report_revision_publishes_immediately_and_absorbs_pending_valuation() {
    let start = Instant::now();
    let mut gate = ReportRevisionGate::new(start);

    assert_eq!(
        gate.observe(
            edges(false, false, true, false),
            start + Duration::from_secs(1)
        ),
        ReportRevisionDecision::default()
    );
    assert_eq!(
        gate.observe(
            edges(true, true, true, false),
            start + Duration::from_secs(2)
        ),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: true,
        }
    );
    assert_eq!(
        gate.observe(
            edges(false, false, false, false),
            start + Duration::from_secs(62)
        ),
        ReportRevisionDecision::default()
    );
    assert_eq!(
        gate.observe(
            edges(true, false, false, false),
            start + Duration::from_secs(63)
        ),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: true,
        }
    );
}

/// `startup.rs:ReportRevisionGate::observe` must wake valuation immediately for a background
/// report page without notifying report readers; tying the wake to the minute boundary stalls
/// outbox processing, while notifying here restores the periodic Analytics freeze.
#[test]
fn background_report_wakes_valuation_without_immediate_ui_refresh() {
    let start = Instant::now();
    let mut gate = ReportRevisionGate::new(start);

    assert_eq!(
        gate.observe(
            edges(false, true, false, false),
            start + Duration::from_secs(1)
        ),
        ReportRevisionDecision {
            notify: false,
            wake_valuation: true,
        }
    );
    assert_eq!(
        gate.observe(
            edges(false, false, false, false),
            start + Duration::from_secs(60)
        ),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: false,
        }
    );
}

/// `startup.rs:ReportRevisionGate::observe` must publish a valuation HEALTH change even when no
/// rows committed, and must not treat it as a report commit.
///
/// Breakage: dropping `edges.valuation_status` from the `background_pending` expression. A
/// stalled worker commits nothing by definition, so the revision would never be published and the
/// report footer's stall chip could not appear until an unrelated report write happened to arrive
/// — which on an idle terminal is never. Folding it into `report_committed` instead would also
/// unpark the worker for a UI-only health transition that has no new valuation work.
#[test]
fn a_health_change_alone_still_reaches_a_revision() {
    let start = Instant::now();
    let mut gate = ReportRevisionGate::new(start);

    assert_eq!(
        gate.observe(
            edges(false, false, false, true),
            start + Duration::from_secs(1)
        ),
        ReportRevisionDecision::default(),
        "a health change never wakes the worker"
    );
    assert_eq!(
        gate.observe(
            edges(false, false, false, false),
            start + Duration::from_secs(60)
        ),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: false,
        },
        "and is published at the next boundary"
    );
}

/// A stopped-writer notice cannot wait for a trade that will never commit. Its publication
/// also covers pending background work without spuriously waking the valuation worker.
#[test]
fn recovery_notice_publishes_without_a_writer_or_a_second_pending_refresh() {
    let start = Instant::now();
    let mut gate = ReportRevisionGate::new(start);
    assert_eq!(
        gate.observe(edges(false, false, true, false), start),
        ReportRevisionDecision::default()
    );
    assert_eq!(
        gate.observe(
            TickEdges {
                recovery_notice: true,
                ..TickEdges::default()
            },
            start + Duration::from_secs(1)
        ),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: false
        },
    );
    assert_eq!(
        gate.observe(TickEdges::default(), start + Duration::from_secs(61)),
        ReportRevisionDecision::default()
    );
}

/// A selection crossing the shorter live debounce must carry dirty chart overrides.
#[test]
fn p2_fix_switch_bypasses_the_chart_autosave_delay() {
    let source = include_str!("../startup.rs");
    let gate = source
        .split_once("let save_charts =")
        .expect("chart gate")
        .1
        .split_once(';')
        .expect("statement")
        .0;
    assert!(
        gate.contains("backend.preset_switch_pending")
            && gate.contains("autosave_due")
            && gate.contains("backend.chart_specs_dirty")
    );
}

/// FireTest cannot publish a real preset through either periodic or final persistence.
#[test]
fn p2_fix_firetest_guards_real_profile_writes() {
    let boot = include_str!("boot.rs");
    assert!(boot.contains("persist_allowed: firetest_config.is_none()"));
    let periodic = boot
        .split_once("if b.persist_allowed {")
        .expect("live permission")
        .1;
    assert!(periodic.contains("dispatch_live_persistence("));
    let quit = boot
        .split_once("if !b.persist_allowed {")
        .expect("quit permission")
        .1;
    assert!(
        quit.find("return").expect("skip")
            < quit.find("snapshot.with_presets(").expect("preset write")
    );
}

/// The recovery notice is published when it appears, when another replaces it, and when it goes
/// away — and not on the ticks in between.
///
/// The latch this replaced fired once, on the first notice. With it the still-running-check
/// notice stayed in Report after the check had passed, until a commit happened to repaint the
/// panel, and a check that then failed never showed its own recording-off notice. Reporting a
/// change on every tick instead would publish a report revision ten times a second.
#[test]
fn recovery_notice_edge_follows_every_change_and_nothing_else() {
    use moon_core::db::report_recovery::RecoveryNotice;

    let running: &'static RecoveryNotice = Box::leak(Box::new(RecoveryNotice::CheckRunning));
    let incomplete: &'static RecoveryNotice =
        Box::leak(Box::new(RecoveryNotice::CheckIncomplete {
            detail: "fixture".into(),
        }));
    let mut shown = None;

    assert!(!super::recovery_notice_changed(&mut shown, None));
    assert!(super::recovery_notice_changed(&mut shown, Some(running)));
    assert!(!super::recovery_notice_changed(&mut shown, Some(running)));
    assert!(super::recovery_notice_changed(&mut shown, Some(incomplete)));
    assert!(!super::recovery_notice_changed(
        &mut shown,
        Some(incomplete)
    ));
    assert!(super::recovery_notice_changed(&mut shown, None));
    assert!(!super::recovery_notice_changed(&mut shown, None));
}

/// Read the startup source governed by the ordering contract.
///
/// Returns:
///     UTF-8 source text of `startup.rs` and `startup/boot.rs` concatenated.
///
/// Both files are read because the ordering these tests pin now spans the two: `run` gathers the
/// uid floor before the event loop, while everything that follows the configuration lives in
/// `boot`. Concatenating in call order keeps the position comparisons below meaningful.
fn startup_source() -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let run = std::fs::read_to_string(root.join("startup.rs")).unwrap();
    let boot = std::fs::read_to_string(root.join("startup").join("boot.rs")).unwrap();
    format!(
        "{run}
{boot}"
    )
}

/// Return the byte position of a required source anchor.
///
/// Args:
///     source: Complete startup source.
///     anchor: Exact architectural call-site anchor.
///
/// Returns:
///     First matching byte position.
fn position(source: &str, anchor: &str) -> usize {
    source
        .find(anchor)
        .unwrap_or_else(|| panic!("missing startup contract anchor: {anchor}"))
}

/// `startup.rs:run` must consume the gate's complete coordination decision; replacing either
/// decision field with the raw dirty flags passes the pure gate tests but restores duplicate UI
/// notifications or stops new reports from waking historical valuation.
#[test]
fn report_revision_decision_stays_wired_to_the_coordination_loop() {
    let source = startup_source();
    let immediate = position(
        &source,
        "consume_report_commit(coord_report_immediate_dirty.as_deref()",
    );
    let background = position(
        &source,
        "consume_report_commit(coord_report_background_dirty.as_deref()",
    );
    let status = position(
        &source,
        "consume_report_commit(coord_valuation_status_dirty.as_deref()",
    );
    let observe = position(&source, "let revision = report_revision_gate.observe(");
    let wake = position(&source, "if revision.wake_valuation");
    let notify = position(&source, "if revision.notify {");

    assert!(immediate < background);
    assert!(background < status);
    assert!(status < observe);
    assert!(observe < wake);
    assert!(wake < notify);
    assert!(source[wake..notify].contains("valuation.wake();"));
    assert!(source[notify..].contains("coord_report_revision.update(cx, |_, cx| cx.notify());"));
}

/// `startup.rs:run` must read the reports uid floor before recovery and recover before the writer.
///
/// Moving `report_recovery::prepare()` above `observed_uid_floor` loses deleted-core uid history
/// when the damaged replica is replaced. Moving it below `app.run` or bypassing the private permit
/// starts a writer before the damaged main/WAL/SHM set has been safely preserved.
#[test]
fn report_recovery_stays_between_uid_floor_and_writer_start() {
    let source = startup_source();
    let uid_floor = position(&source, "let uid_floor = observed_uid_floor");
    let recovery = position(
        &source,
        "let report_write_permit = moon_core::db::report_recovery::prepare()",
    );
    let app_run = position(&source, "app.run(move |cx|");
    let writer = position(
        &source,
        "report_write_permit.and_then(moon_core::db::spawn_writer)",
    );

    assert!(uid_floor < recovery);
    assert!(recovery < app_run);
    assert!(app_run < writer);
}

/// A drag dirties the layout on every 100 ms tick; the live snapshot is dispatched at most once
/// per [`crate::persistence::coordinator::DOCK_DISPATCH_INTERVAL`], and the dirty flag survives every deferred tick.
#[test]
fn dock_dispatch_admits_two_of_ten_marks_at_100ms_steps() {
    let start = Instant::now();
    let mut last = None;
    let mut dirty = false;
    let mut dispatches = 0;
    for step in 0..10u64 {
        let now = start + Duration::from_millis(step * 100);
        dirty = true;
        if crate::persistence::coordinator::dock_dispatch_due(last, now) {
            dispatches += 1;
            dirty = false;
            last = Some(now);
        }
        if step % 5 != 0 {
            assert!(dirty, "a deferred tick at {step} keeps the edit dirty");
        }
    }
    assert_eq!(dispatches, 2);
    assert!(dirty, "the trailing edit stays dirty for the next window");
}

/// A link that commits on an otherwise idle tick must publish once without waking valuation.
#[test]
fn late_exit_commit_refreshes_idle_chart() {
    let now = Instant::now();
    let mut gate = ReportRevisionGate::new(now);
    let late = TickEdges {
        exit_archive: true,
        ..Default::default()
    };
    assert_eq!(
        gate.observe(late, now),
        ReportRevisionDecision {
            notify: true,
            wake_valuation: false
        }
    );
    assert_eq!(
        gate.observe(TickEdges::default(), now),
        ReportRevisionDecision::default()
    );
}

#[test]
fn a_sealed_layout_shows_the_failure_without_retrying() {
    use crate::persistence::coordinator::{PersistenceAck, PersistenceClasses};
    use crate::test_support::fixtures;
    use moon_core::config::{paths, preserve_unreadable_config};
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::a_sealed_layout_shows_the_failure_without_retrying"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, _| {
                let fail = PersistenceAck {
                    retry_install: false,
                    classes: PersistenceClasses {
                        layout: true,
                        classic: true,
                        ..Default::default()
                    },
                    succeeded: Default::default(),
                };
                for sealed in [false, true] {
                    b.layout_dirty = false;
                    b.dock_dirty = false;
                    b.detached_dirty = false;
                    if sealed {
                        preserve_unreadable_config(&paths::layout_path());
                        preserve_unreadable_config(&paths::detached_path());
                    }
                    super::apply_persistence_ack(b, fail);
                    assert!(b.layout_save_failed);
                    assert_eq!(b.layout_dirty, !sealed);
                    assert_eq!(b.dock_dirty, !sealed);
                    assert_eq!(b.detached_dirty, !sealed);
                }
                assert!(
                    moon_core::config::config_problems()
                        .sealed
                        .contains(&paths::layout_path())
                );
            });
        },
    );
}
