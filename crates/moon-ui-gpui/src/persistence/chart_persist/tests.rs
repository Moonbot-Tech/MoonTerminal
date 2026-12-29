//! Persistence compatibility for the chart-tab schema: detached window geometry and the
//! per-tab display overrides that arrived after files were already on disk.

use super::*;

/// A protected companion must not requeue every successful primary write.
#[test]
fn sealed_companion_does_not_retry_the_primary() {
    use crate::persistence::coordinator::{PersistenceCoordinator, PersistenceSnapshot};
    crate::test_support::fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::sealed_companion_does_not_retry_the_primary"
        ),
        || {
            assert!(save_all(&[]));
            let path = paths::chart_hosts_path();
            let future = r#"{"version":2,"charts":[]}"#;
            std::fs::write(&path, future).unwrap();
            let mut tabs = load_all();
            tabs.push(ChartTabSpec::new("UNIT_01".into(), 0, ChartBucket::Shared));
            for scale in [0.1, 0.2] {
                tabs[0].scale = Some(scale);
                let mut worker = PersistenceCoordinator::start();
                assert!(worker.dispatch(PersistenceSnapshot::empty().with_charts(tabs.clone())));
                let ack = worker.finish_pending().unwrap();
                assert!(!ack.failed().charts);
                assert_eq!(load_all()[0].scale, Some(scale));
                assert_eq!(std::fs::read_to_string(&path).unwrap(), future);
            }
        },
    );
}

/// A startup fallback must not erase saved tabs when a parse or read failure later disappears.
#[test]
fn failed_chart_load_does_not_replace_stored_tabs() {
    const ROOT: &str = "MOON_CHART_PRESERVATION_ROOT";
    const MODE: &str = "MOON_CHART_PRESERVATION_MODE";
    let Some(root) = std::env::var_os(ROOT) else {
        for mode in ["corrupt", "unreadable"] {
            let root = std::env::temp_dir()
                .join(format!("moon-chart-preserve-{mode}-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "persistence::chart_persist::tests::failed_chart_load_does_not_replace_stored_tabs", "--nocapture"])
                .env(ROOT, &root).env(MODE, mode).output().unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{mode}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    };
    assert!(paths::set_data_dir_override(root.into()));
    let path = paths::charts_path();
    let unreadable = std::env::var(MODE).unwrap() == "unreadable";
    let original = b"[{broken saved tabs";
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    if unreadable {
        std::fs::create_dir(&path).unwrap();
    } else {
        std::fs::write(&path, original).unwrap();
    }
    let tabs = load_all();
    assert!(tabs.is_empty());
    if unreadable {
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, original).unwrap();
    }
    assert!(!save_all(&tabs));
    assert_eq!(std::fs::read(path).unwrap(), original);
}

/// A `charts.json` written before chart geometry carried a display identity must still load, and a
/// geometry that names no display must not start writing the key.
///
/// `detached` inside this file is what reopens a chart tab as its own window; a decode broken by
/// the new field would turn every detached chart back into an in-window tab on the next launch.
#[test]
fn detached_chart_geometry_without_a_display_identity_still_loads() {
    let legacy = r#"{"x":400,"y":260,"w":900,"h":620}"#;
    let geom: WinGeom = serde_json::from_str(legacy).expect("a pre-display WinGeom must decode");
    assert_eq!((geom.x, geom.y, geom.w, geom.h), (400, 260, 900, 620));
    assert_eq!(geom.display_uuid, None);

    let re_encoded = serde_json::to_string(&geom).expect("geometry must re-encode");
    assert!(
        !re_encoded.contains("display_uuid"),
        "a geometry with no display must keep the file's previous shape"
    );

    let identity = uuid::Uuid::from_u128(0x1234_5678_9abc_def0_1234_5678_9abc_def0);
    let saved = WinGeom {
        display_uuid: Some(identity),
        ..geom
    };
    let back: WinGeom = serde_json::from_str(&serde_json::to_string(&saved).unwrap())
        .expect("geometry must round-trip");
    assert_eq!(back.display_uuid, Some(identity));
    assert_eq!(
        back, saved,
        "equality must cover the display: on macOS the same x/y on another monitor is a real move"
    );
}

/// A `charts.json` written before chart-drawing settings were per tab must still load, and its tabs
/// must come back with NO override — that is what makes them keep following `layout.chart_graphics`
/// and leaves every existing installation looking exactly as it did.
#[test]
fn a_spec_without_chart_graphics_loads_as_inheriting_the_global_default() {
    let legacy = r#"{"group":"main","num":2,"bucket":"Shared","candle_view":null}"#;
    let spec: ChartTabSpec = serde_json::from_str(legacy).expect("a pre-graphics spec must decode");
    assert_eq!(
        spec.chart_graphics, None,
        "no override means: follow the global default"
    );
    assert_eq!(spec.num, 2);

    let saved = ChartTabSpec {
        chart_graphics: Some(moon_core::config::ChartGraphicsCfg {
            trade_arrow_scale: 1.6,
            connector_thickness_px: 3.0,
            show_real_trades: true,
            show_emulator_trades: false,
            hide_closed_sell_line: false,
            ..moon_core::config::ChartGraphicsCfg::default()
        }),
        ..ChartTabSpec::new("main".to_string(), 2, ChartBucket::Shared)
    };
    let back: ChartTabSpec = serde_json::from_str(&serde_json::to_string(&saved).unwrap())
        .expect("a spec with an override must round-trip");
    assert_eq!(back.chart_graphics, saved.chart_graphics);
}

/// A file written before the arrival-border looks existed decodes with both unset, which the stack
/// resolves to the accent stroke that ends with its pulses; a chosen pair round-trips.
#[test]
fn a_spec_without_arrival_frame_looks_loads_as_unset_and_a_chosen_pair_round_trips() {
    let legacy = r#"{"group":"main","num":3,"bucket":"Shared","arrival_flash":false}"#;
    let spec: ChartTabSpec = serde_json::from_str(legacy).expect("a pre-looks spec must decode");
    assert_eq!(spec.arrival_flash, Some(false));
    assert_eq!(spec.arrival_core_color, None);
    assert_eq!(spec.arrival_hold, None);

    let saved = ChartTabSpec {
        arrival_core_color: Some(true),
        arrival_hold: Some(false),
        ..ChartTabSpec::new("main".to_string(), 3, ChartBucket::Shared)
    };
    let back: ChartTabSpec = serde_json::from_str(&serde_json::to_string(&saved).unwrap())
        .expect("a spec with the looks set must round-trip");
    assert_eq!(back.arrival_core_color, Some(true));
    assert_eq!(back.arrival_hold, Some(false));
}

/// A genuine empty `charts.json` (`[]`) must not look unreadable: a one-shot migration that
/// treats it as a parse failure never commits its marker.
#[test]
fn an_empty_charts_array_is_not_unreadable() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::an_empty_charts_array_is_not_unreadable"),
        || {
            let path = paths::charts_path();
            assert!(load_all().is_empty() && !moon_core::config::is_sealed(&path));
            for text in ["[]", "", "{not json"] {
                std::fs::write(&path, text).unwrap();
                assert!(load_all().is_empty());
                assert_eq!(moon_core::config::is_sealed(&path), text == "{not json");
            }
        },
    );
}

/// Dropping either state field loses a detached chart's native state on restart;
/// losing serde defaults rejects legacy files and drops their detached tabs.
#[test]
fn detached_chart_native_state_survives_json_with_legacy_defaults() {
    use gpui::{Bounds, WindowBounds, point, px, size};

    for (fields, expected) in [
        ("", "windowed"),
        (r#","maximized":true"#, "maximized"),
        (r#","fullscreen":true"#, "fullscreen"),
        (r#","maximized":true,"fullscreen":true"#, "fullscreen"),
        (r#","maximized":"invalid","fullscreen":null"#, "windowed"),
    ] {
        let json = format!(
            r#"{{"group":"main","num":2,"bucket":"Shared","detached":{{"x":400,"y":260,"w":900,"h":620{fields}}}}}"#
        );
        let spec: ChartTabSpec = serde_json::from_str(&json).unwrap();
        let back: ChartTabSpec =
            serde_json::from_str(&serde_json::to_string(&spec).unwrap()).unwrap();
        let geom = back.detached.expect("the chart must remain detached");
        let rect = Bounds {
            origin: point(px(geom.x as f32), px(geom.y as f32)),
            size: size(px(geom.w as f32), px(geom.h as f32)),
        };
        let (state, restored) = match crate::window::windowing::window_bounds_for(
            geom.maximized,
            geom.fullscreen,
            rect,
        ) {
            WindowBounds::Windowed(bounds) => ("windowed", bounds),
            WindowBounds::Maximized(bounds) => ("maximized", bounds),
            WindowBounds::Fullscreen(bounds) => ("fullscreen", bounds),
        };
        assert_eq!(state, expected);
        assert_eq!(restored.origin, point(px(400.0), px(260.0)));
        assert_eq!(restored.size, size(px(900.0), px(620.0)));
    }
}

/// A legacy save may replace the bare file without ever learning about the second host.
#[test]
fn copies_survive_a_legacy_save_and_join_the_uid_remap() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::copies_survive_a_legacy_save_and_join_the_uid_remap"
        ),
        || {
            let mut specs = vec![ChartTabSpec::new("UNIT_01".into(), 1, ChartBucket::Core(1))];
            let legacy = serde_json::to_string_pretty(&specs).unwrap();
            assert!(!legacy.contains("\"host\"") && !legacy.contains("\"tab\""));
            assert!(save_all(&specs));
            assert_eq!(
                std::fs::read_to_string(paths::charts_path()).unwrap(),
                legacy
            );
            assert!(!paths::chart_hosts_path().exists());
            upsert(
                &mut specs,
                "UNIT_01",
                "ChartTabs~copy",
                1,
                &ChartBucket::Core(1),
                |s| {
                    s.tab = "add".into();
                    s.scale = Some(8.);
                },
            );
            assert!(save_all(&specs));
            assert_eq!(
                std::fs::read_to_string(paths::charts_path()).unwrap(),
                legacy
            );
            std::fs::write(paths::charts_path(), "[]").unwrap();
            let mut copies = load_all();
            assert_eq!(copies.len(), 1);
            assert_eq!(copies[0].host, "ChartTabs~copy");
            assert_eq!(copies[0].tab, "add");
            assert_eq!(copies[0].scale, Some(8.));
            let mut config = fixtures::app_config(1);
            config.servers[0].uid = 42;
            remap_core_ids(&mut copies, &config.servers);
            assert_eq!(max_core_uid(&copies), Some(42));
        },
    );
}

/// A newer companion stays byte-identical across a delayed save of the fallback.
#[test]
fn a_newer_host_format_is_sealed() {
    crate::test_support::fixtures::in_own_data_dir(
        concat!(module_path!(), "::a_newer_host_format_is_sealed"),
        || {
            assert!(save_all(&[]));
            let path = paths::chart_hosts_path();
            std::fs::write(&path, "").unwrap();
            assert!(load_all().is_empty());
            assert!(!moon_core::config::is_sealed(&path));
            let future = r#"{"version":2,"charts":[]}"#;
            std::fs::write(&path, future).unwrap();
            assert!(!save_all(&load_all()));
            assert_eq!(std::fs::read_to_string(path).unwrap(), future);
        },
    );
}
