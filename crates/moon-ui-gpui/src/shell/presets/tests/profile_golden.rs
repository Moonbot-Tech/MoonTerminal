//! A complete version-one profile across a preset round trip and a second process start.

use std::{cell::RefCell, collections::BTreeMap, fs, path::Path, rc::Rc};

use gpui::{AppContext, Entity, TestAppContext, VisualTestContext, WindowHandle, px, size};
use moon_core::config::presets::{PresetId, PresetMode};
use moon_core::config::{DetectViewFile, WindowLayout, paths};
use moon_ui::Root;
use serde_json::{Value, json};

use crate::Backend;
use crate::chrome::lite::{LiteControl, LiteView};
use crate::persistence::coordinator::PersistenceCoordinator;
use crate::persistence::{auto_dock_persist, chart_persist, dock_persist, window_state_persist};
use crate::shell::Shell;
use crate::shell::presets::topology;
use crate::startup::boot::{BackendParts, load_presets, new_backend};
use crate::test_support::fixtures;
use crate::window::detached;

const GROUP: &str = "UNIT_01";
const USER: &str = "00000000-0000-4000-8000-000000000011";
const PROFILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../moon-core/src/config/presets/fixtures/v1/profile"
);

/// Install the fixture into the child's private profile, leaving the frozen inputs untouched.
fn install(numbered: bool) {
    fs::create_dir_all(paths::user_presets_dir()).expect("profile");
    let source = Path::new(PROFILE);
    for path in [
        paths::layout_path(),
        paths::charts_path(),
        paths::docks_path(),
        paths::detached_path(),
        paths::auto_dock_path(),
        paths::detects_view_path(),
        paths::presets_state_path(),
        paths::user_presets_dir().join(format!("{USER}.json")),
    ] {
        let relative = path.strip_prefix(paths::cfg_dir()).expect("config file");
        fs::copy(source.join(relative), &path).expect("install v1 file");
    }
    if !numbered {
        let path = paths::presets_state_path();
        let mut old: Value =
            serde_json::from_slice(&fs::read(&path).expect("journal")).expect("v1");
        old.as_object_mut()
            .expect("journal")
            .remove("format")
            .expect("version");
        fs::write(path, old.to_string()).expect("older journal");
    }
}

/// A real Shell with a synthetic core and the normal startup loaders.
struct Profile {
    backend: Entity<Backend>,
    shell: Entity<Shell>,
    window: WindowHandle<Root>,
    app: TestAppContext,
}

impl Profile {
    /// Build a fresh backend from the files currently on disk.
    fn start(version: u32) -> Self {
        let mut app = fixtures::visual_app();
        app.update(moon_ui::init);
        let mut layout = WindowLayout::load(moon_core::config::profile_age());
        let chart_specs = chart_persist::load_all();
        let (dock_states, detached) = window_state_persist::load_all();
        let auto = auto_dock_persist::load().into_startup_state();
        let detects_view = DetectViewFile::load();
        let presets = load_presets(
            &[GROUP.into()],
            &mut layout,
            &dock_states,
            auto.topology.as_ref().map(|s| &s.topology),
            &detects_view,
            &chart_specs,
            &detached,
            true,
        );
        assert!(presets.writable && !presets.dirty);
        assert_eq!(presets.state.users.len(), 1);
        assert_eq!(presets.state.format, version);
        assert_eq!(chart_specs.len(), 3);
        assert_eq!(layout.auto_workspace_rail_width(), 372.);
        let mut cfg = fixtures::app_config(1);
        for server in &mut cfg.servers {
            server.synthetic = true;
        }
        let parts = BackendParts {
            cfg,
            layout,
            layout_dirty: presets.policy_changed,
            epoch: 0.,
            persistence: Rc::new(RefCell::new(PersistenceCoordinator::start())),
            reports: None,
            valuation: None,
            crowd_live: false,
            detects_view,
            presets: presets.state,
            presets_dirty: presets.dirty,
            presets_writable: presets.writable,
            dock_states,
            auto_dock_startup: auto,
            firetest: None,
            detached,
            chart_specs,
            figures: Default::default(),
        };
        let backend = app.update(|cx| new_backend(parts, cx).0);
        app.update(|cx| {
            dock_persist::register_panels(cx, backend.clone(), 0.);
            let names = dock_persist::instance_names(backend.read(cx));
            dock_persist::register_instances(cx, &backend, 0., names);
        });
        let mut shell = None;
        let window = app.open_window(size(px(1600.), px(900.)), |window, cx| {
            let view = cx.new(|cx| {
                Shell::new(
                    backend.clone(),
                    GROUP.into(),
                    None,
                    0.,
                    Default::default(),
                    window,
                    cx,
                )
            });
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        backend.update(&mut app, |b, cx| {
            b.group_windows.insert(GROUP.into(), window);
            cx.notify();
        });
        app.update(|cx| detached::respawn_all(&backend, cx));
        let mut profile = Self {
            backend,
            shell: shell.expect("shell"),
            window,
            app,
        };
        profile.settle();
        profile
    }

    /// Drive the deferred restore of detached windows and the dock's measured refit.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.app
                .executor()
                .advance_clock(std::time::Duration::from_millis(5));
            self.app.run_until_parked();
            let mut visual = VisualTestContext::from_window(self.window.into(), &self.app);
            visual.update(|window, _| window.refresh());
            visual.simulate_frame();
        }
        self.app.run_until_parked();
    }

    /// Switch through the picker path and deliver the resulting layout events.
    fn choose(&mut self, id: &PresetId) {
        self.window
            .update(&mut self.app, |_, window, cx| {
                self.shell.update(cx, |shell, cx| {
                    assert!(shell.switch_preset(PresetMode::Manual, id, window, cx));
                });
            })
            .expect("group window");
        self.settle();
    }

    /// Let the hidden tab's book suspension timer release its AddChartStack before teardown.
    fn finish(self) {
        self.app
            .executor()
            .advance_clock(std::time::Duration::from_secs(6));
        self.app.run_until_parked();
    }

    /// Save all authorities including the current dock and the detached window as a pair.
    fn save(&mut self) {
        self.app.update(|cx| {
            let b = self.backend.read(cx);
            let dump = self.shell.read(cx).dock.read(cx).dump(cx);
            let mut docks = b.dock_states.clone();
            docks
                .entry(GROUP.into())
                .or_default()
                .store(dump, b.manual_fits.get(GROUP));
            assert!(window_state_persist::save_all(&docks, &b.detached));
            assert!(b.layout.save() && b.presets.save() && b.detects_view.save());
            assert!(chart_persist::save_all(&b.chart_specs));
            assert!(auto_dock_persist::save(
                &auto_dock_persist::StoredAutoDock {
                    topology: b.auto_dock_topology().expect("auto dock").clone(),
                    shares: b.auto_dock_shares().to_vec(),
                }
            ));
        });
    }

    /// Observe the live roots separately from the captured topology with the Orders slot.
    fn observe(&mut self) -> Value {
        let snapshot = self
            .window
            .update(&mut self.app, |_, window, cx| {
                self.shell.update(cx, |shell, cx| {
                    shell.preset_snapshot(window, cx).expect("capture")
                })
            })
            .expect("group window");
        let (dump, host) = self.app.update(|cx| {
            let shell = self.shell.read(cx);
            let size = shell.dock_extent.get();
            (
                shell.dock.read(cx).dump(cx),
                [size.width.into(), size.height.into()],
            )
        });
        let live = topology::raw_pixels(&dump);
        assert!(live.right_closed);
        assert!(!live.panel_names().iter().any(|name| name == "Orders"));
        // Live panels do not expose body selectors. Replay this exact dump into a second
        // real dock with named bodies, at the measured size of the first one.
        let mut probe = TestAppContext::single();
        let mut stage = super::restart::reopened_tree(&mut probe, &live, &dump.into(), host);
        let mut rectangles = BTreeMap::new();
        for name in ["ChartTabs", "Report", "Log", "Detects", "Orders"] {
            if let Some(b) = stage.visual.debug_bounds(name) {
                let rect = [b.origin.x, b.origin.y, b.size.width, b.size.height];
                rectangles.insert(name, rect.map(|p| f32::from(p).round() as i32));
            }
        }
        assert!(rectangles.contains_key("ChartTabs"));
        self.app.update(|cx| {
            let b = self.backend.read(cx);
            assert!(b.is_detached(GROUP, "Orders"));
            let view = LiteView::for_group(&b.layout, GROUP);
            let controls: Vec<_> = LiteControl::ALL
                .into_iter()
                .filter(|c| view.shows(*c))
                .map(LiteControl::key)
                .collect();
            let mut charts = json!(b.chart_specs);
            for chart in charts.as_array_mut().expect("specs") {
                chart
                    .as_object_mut()
                    .expect("spec")
                    .retain(|_, value| !value.is_null());
            }
            json!({
                "manual": b.presets.active(GROUP, PresetMode::Manual),
                "auto": b.presets.active(GROUP, PresetMode::Auto),
                "auto_dock": b.auto_dock_topology(),
                "rail": b.auto_workspace_rail_width(),
                "slots": snapshot.get("manual_dock"),
                "dock": live, "detached": b.detached, "rectangles": rectangles,
                "charts": charts, "tabs": snapshot.get("chart_tabs"),
                "columns": snapshot.get("columns"),
                "controls": controls, "sizes": view.size_buttons(), "sells": view.sell_buttons(),
                "silence": b.layout.lite_silences(GROUP),
                "detect_size": b.detects_view.group(GROUP).size,
            })
        })
    }
}

/// Read the startup state, round-trip it through the picker, then reload only saved files.
fn observe_profile(numbered: bool) -> Value {
    let _locale = crate::test_locale::force("en");
    install(numbered);
    let mut profile = Profile::start(1);
    let start = profile.observe();
    profile.choose(&PresetId::builtin("scalping"));
    profile.choose(&PresetId::user(USER));
    let returned = profile.observe();
    profile.save();
    profile.finish();
    let mut profile = Profile::start(1);
    let restarted = profile.observe();
    profile.finish();
    json!({"start": start, "returned": returned, "restarted": restarted})
}

/// Keep each boot sequence in a disposable process because the data root is write-once.
fn check(test: &str, numbered: bool) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let actual = observe_profile(numbered);
            let expected = fs::read(Path::new(PROFILE).with_file_name("profile.expected.json"))
                .expect("recorded profile");
            let actual = serde_json::to_vec(&actual).expect("observation");
            assert_eq!(
                serde_json::from_slice::<Value>(&actual).expect("frame"),
                serde_json::from_slice::<Value>(&expected).expect("golden")
            );
        });
    });
}

/// Exercise both dock adapters over a real dump, including an unmarked old layout.
fn marks(profile: &mut Profile, expect_mark: bool) {
    use moon_core::config::presets::Sections;
    profile
        .window
        .update(&mut profile.app, |_, window, cx| {
            profile.shell.update(cx, |shell, cx| {
                for (mode, key) in [
                    (PresetMode::Manual, "manual_dock"),
                    (PresetMode::Auto, "auto_dock"),
                ] {
                    let mut ctx = shell.lease(mode, window, cx);
                    let glue = crate::presets::GLUES
                        .iter()
                        .find(|glue| glue.key() == key)
                        .expect("dock glue");
                    let mut tree = glue.capture(&mut ctx).expect("live layout");
                    assert_eq!(tree.get("engine"), expect_mark.then_some(&json!("editor")));
                    let id = ctx.shell.backend.read(ctx.app).presets.active(GROUP, mode);
                    tree["engine"] = json!("editor");
                    for _ in 0..2 {
                        ctx.apply(mode, &id, &Sections::from([(key.into(), tree)]), true);
                        tree = glue.capture(&mut ctx).expect("applied dock");
                        assert_eq!(tree["engine"], "editor");
                    }
                }
            });
        })
        .expect("group window");
}

/// Check copy settings through switch, discard of backend state, restart and Reset.
#[test]
fn live_settings_and_engine_survive_restart() {
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::live_settings_and_engine_survive_restart"),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                install(true);
                let user = PresetId::user(USER);
                let mut profile = Profile::start(1);
                let current = |profile: &mut Profile| {
                    profile.app.update(|cx| {
                        profile
                            .backend
                            .read(cx)
                            .block(GROUP, "Orders~copy")
                            .and_then(|e| e.header)
                    })
                };
                profile.backend.update(&mut profile.app, |b, cx| {
                    b.edit_block(GROUP, "Orders~copy", |entry| entry.header = Some(false), cx);
                });
                profile.choose(&PresetId::builtin("scalping"));
                assert_eq!(current(&mut profile), None);
                profile.choose(&user);
                assert_eq!(current(&mut profile), Some(false));
                marks(&mut profile, false);
                profile.save();
                profile.finish();
                let mut profile = Profile::start(2);
                assert_eq!(current(&mut profile), Some(false));
                marks(&mut profile, true);
                profile
                    .window
                    .update(&mut profile.app, |_, window, cx| {
                        profile.shell.update(cx, |shell, cx| {
                            assert!(shell.reset_preset(PresetMode::Manual, &user, window, cx));
                        });
                        let b = profile.backend.read(cx);
                        assert!(b.presets.groups[GROUP].live_manual.engine.is_none());
                    })
                    .expect("group window");
                assert_eq!(current(&mut profile), None);
                profile.finish();
            });
        },
    );
}

/// A new loader must not change any of the three views for an existing profile.
#[test]
fn numbered_profile() {
    check(concat!(module_path!(), "::numbered_profile"), true);
}

/// Before journals carried a version they had exactly the same startup semantics.
#[test]
fn unnumbered_profile() {
    check(concat!(module_path!(), "::unnumbered_profile"), false);
}

/// Exercise the real mode observer and record both the shared and installed layouts.
fn observe_mode_switch() -> Value {
    use moon_core::config::WorkspaceMode;

    let _locale = crate::test_locale::force("en");
    install(true);
    let mut profile = Profile::start(1);
    let mut frames = Vec::new();
    for mode in [WorkspaceMode::AutoTrading, WorkspaceMode::Classic] {
        profile.backend.update(&mut profile.app, |b, cx| {
            assert!(b.set_workspace_mode(GROUP, mode, cx));
        });
        profile.settle();
        frames.push(profile.app.update(|cx| {
            let shell = profile.shell.read(cx);
            assert_eq!(shell.applied_workspace_mode, mode);
            let b = profile.backend.read(cx);
            json!({
                "dock": topology::raw_pixels(&shell.dock.read(cx).dump(cx)),
                "shared": b.auto_dock_topology(),
                "rail": b.auto_workspace_rail_width(),
                "width": f32::from(shell.dock_extent.get().width),
            })
        }));
    }
    profile.finish();
    Value::Array(frames)
}

/// A second crash after restart must still replay any installation whose live write failed.
#[test]
fn restarted_install_survives_draft_and_failed_live_writes() {
    use crate::persistence::coordinator::PersistenceSnapshot;
    use moon_core::config::presets::{LoadResult, PresetState};
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::restarted_install_survives_draft_and_failed_live_writes"
        ),
        || {
            fixtures::on_visual_stack(|| {
                install(true);
                let journal = || {
                    let LoadResult::Loaded(state) = PresetState::load() else {
                        panic!("missing journal");
                    };
                    *state
                };
                let mut pending = journal();
                pending.group_mut(GROUP).pending_manual_apply = true;
                assert!(pending.save());
                let mut profile = Profile::start(1);
                profile.backend.update(&mut profile.app, |b, _| {
                    assert!(!b.presets.groups[GROUP].pending_manual_apply);
                    let writer = b.persistence.clone();
                    let mut queue = writer.borrow_mut();
                    assert!(queue.queue_draft(b.presets.clone()));
                    queue.finish_pending();
                    assert!(journal().groups[GROUP].pending_manual_apply);
                    for path in [
                        paths::layout_path(),
                        paths::docks_path(),
                        paths::charts_path(),
                    ] {
                        let original = path.with_extension("before");
                        fs::rename(&path, &original).expect("retire original");
                        fs::create_dir(&path).expect("block live file");
                        assert!(
                            queue.dispatch(
                                PersistenceSnapshot::empty()
                                    .with_presets(b.presets.clone())
                                    .with_classic(b.dock_states.clone(), b.detached.clone())
                                    .with_layout(b.layout.clone())
                                    .with_charts(b.chart_specs.clone())
                                    .after_switch(true)
                            )
                        );
                        let ack = queue.finish_pending().expect("failed live write");
                        assert!(ack.failed().presets);
                        assert!(journal().groups[GROUP].pending_manual_apply);
                        b.preset_switch_pending = false;
                        crate::startup::apply_persistence_ack(b, ack);
                        assert!(b.preset_switch_pending, "retry must include charts");
                        fs::remove_dir(&path).expect("unblock live file");
                        fs::rename(&original, &path).expect("restore original");
                    }
                    assert!(
                        queue.dispatch(
                            PersistenceSnapshot::empty()
                                .with_presets(b.presets.clone())
                                .with_classic(b.dock_states.clone(), b.detached.clone())
                                .with_layout(b.layout.clone())
                                .with_charts(b.chart_specs.clone())
                        )
                    );
                    assert_eq!(
                        queue.finish_pending().expect("retry").failed(),
                        Default::default()
                    );
                    assert!(!journal().groups[GROUP].pending_manual_apply);
                });
                profile.finish();
            })
        },
    );
}

/// Catch changes to the old Auto rail and dock that a Manual-only restore would miss.
#[test]
fn profile_mode_switch() {
    fixtures::in_own_data_dir(concat!(module_path!(), "::profile_mode_switch"), || {
        fixtures::on_visual_stack(|| {
            let expected =
                fs::read(Path::new(PROFILE).with_file_name("profile_auto.expected.json"))
                    .expect("recorded mode switch");
            let actual = serde_json::to_vec(&observe_mode_switch()).expect("frames");
            assert_eq!(
                serde_json::from_slice::<Value>(&actual).expect("frames"),
                serde_json::from_slice::<Value>(&expected).expect("golden")
            );
        });
    });
}

/// Record the reference once, using an explicit ignored child in its own data directory.
#[test]
#[ignore = "writes the frozen profile observation"]
fn write_profile() {
    record(
        concat!(module_path!(), "::write_profile"),
        "profile.expected.json",
        || observe_profile(true),
    );
}

/// Record only the Auto round trip without replacing the Manual reference.
#[test]
#[ignore = "writes the frozen mode switch observation"]
fn write_auto_profile() {
    record(
        concat!(module_path!(), "::write_auto_profile"),
        "profile_auto.expected.json",
        observe_mode_switch,
    );
}

/// Use a separate data root per writer so both references can be recorded independently.
fn record(test: &'static str, file: &'static str, observe: fn() -> Value) {
    const ROOT: &str = "MOON_TEST_DATA_ROOT";
    if std::env::var_os(ROOT).is_some() {
        fixtures::in_own_data_dir(test, || {
            fixtures::on_visual_stack(move || {
                let text = serde_json::to_string_pretty(&observe()).expect("profile");
                fs::write(Path::new(PROFILE).with_file_name(file), text + "\n").expect("golden");
            });
        });
        return;
    }
    let root = std::env::temp_dir().join(format!("moon-{file}-{}", std::process::id()));
    fs::create_dir(&root).expect("private directory");
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            test.split_once("::").expect("test name").1,
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(ROOT, &root)
        .output();
    fs::remove_dir_all(&root).expect("remove private profile");
    let output = output.expect("test process");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
