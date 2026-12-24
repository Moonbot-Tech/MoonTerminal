//! The first start with presets on a profile of an older version, from that profile's files.
//!
//! Every test runs in a data directory of its own and goes through the startup loaders, so the
//! profile's age comes from the disk as it does in the terminal.

use gpui::TestAppContext;
use moon_core::config::presets::sections::{columns::ColumnsSection, lite::LiteSectionPayload};
use moon_core::config::presets::{
    LoadResult, MINE_AUTO, MINE_MANUAL, PresetId, PresetMode, PresetState, PresetTopology, Sections,
};
use moon_core::config::{ChartBucket, DetectViewFile, LiteCfg, WindowLayout, lite, paths};
use serde_json::{Value, json};

use super::restart::reopened_tree;
use super::strip::{Stage, stand_ins};
use crate::chart_tabs::presets::{keep_shown, update_closed};
use crate::persistence::auto_dock_persist::{self, StoredAutoDock};
use crate::persistence::chart_persist::{self, ChartTabSpec};
use crate::persistence::dock_persist::{self, DOCK_VERSION, DockMap};
use crate::persistence::{table_persist, window_state_persist};
use crate::presets::builtin::BUILTINS;
use crate::shell::presets::sections::{
    auto_dock, chart_tabs, chart_view, columns, lite as lite_section, manual_dock,
};
use crate::shell::presets::{DockFit, PresetCx, factory, migration, restored_sections, topology};
use crate::shell::workspace::{resolved_auto_workspace_tab, width_beside_rail};
use crate::startup::boot::load_presets;
use crate::test_support::fixtures::in_own_data_dir;

const GROUP: &str = "GROUP_A";
/// A group whose cores are switched off while the upgrade runs.
const CLOSED: &str = "GROUP_B";
/// The maximized window. Its saved size is the smaller restored one.
const WINDOW: [f32; 2] = [2400., 1391.];
const DOCK_HEIGHT: f32 = 1296.;
const RAIL: f32 = 420.;
const MODES: [PresetMode; 2] = [PresetMode::Manual, PresetMode::Auto];

/// Write one JSON file of the older version.
fn write(path: std::path::PathBuf, value: &Value) {
    std::fs::create_dir_all(path.parent().expect("folder")).expect("config folder");
    std::fs::write(path, value.to_string()).expect("profile file");
}

/// The files an older version leaves behind, with nothing a newer one adds to them.
fn write_older_profile() {
    let mut old = WindowLayout::default();
    old.groups.insert(
        GROUP.into(),
        serde_json::from_value(json!({"x":0, "y":0, "w":1100, "h":700, "maximized":true}))
            .expect("window"),
    );
    old.auto_workspace_rail_width = Some(RAIL);
    old.auto_workspace_tab_by_group
        .insert(GROUP.into(), "Assets".into());
    old.lite = Some(LiteCfg {
        on: true,
        ..Default::default()
    });
    for (base, keys) in [
        ("orders-table", ["core", "side"]),
        ("report-table-v2", ["buydate", "coin"]),
    ] {
        old.table_visible_columns.insert(
            table_persist::ctx_id(base, false),
            keys.map(String::from).to_vec(),
        );
    }
    assert!(old.save());

    let panel = |name: &str| json!({"panel_name":name, "children":[], "info":{"panel":null}});
    let node = |name: &str, children: Vec<Value>, info: Value| json!({"panel_name":name, "children":children, "info":info});
    let top = node(
        "stack",
        vec![
            panel("ChartTabs"),
            // A strip left with a single panel.
            node(
                "tabs",
                vec![panel("Detects")],
                json!({"tabs":{"active_index":0}}),
            ),
        ],
        json!({"stack":{"sizes":[0.0, 300.0], "axis":0}}),
    );
    let home = ["Orders", "Report", "News", "Log"].map(panel).to_vec();
    let home = node("tabs", home, json!({"tabs":{"active_index":3}}));
    let dock = json!({
        "version": DOCK_VERSION,
        "center": node("stack", vec![top, home], json!({"stack":{"sizes":[0.0, 267.0], "axis":1}}))
    });
    write(paths::docks_path(), &json!({(GROUP):dock, (CLOSED):dock}));

    // Two strips, and columns wider than the restored window.
    write(
        paths::auto_dock_path(),
        &json!({"center":{
            "kind":"split", "horizontal":false, "sizes":[null, 267.0], "items":[
                {"kind":"split", "horizontal":true, "sizes":[null, 640.0, 500.0], "items":[
                    {"kind":"tabs", "names":["ChartTabs", "Report", "Assets"]},
                    {"kind":"tabs", "names":["CoreStatus", "Log"]},
                    {"kind":"panel", "name":"Detects"}
                ]},
                {"kind":"panel", "name":"Orders"}
            ]
        }}),
    );

    // Main, a detect tab that does not reopen, and two sets with settings of their own.
    let mut specs = vec![
        ChartTabSpec::new(GROUP.into(), 0, ChartBucket::Shared),
        ChartTabSpec::new(GROUP.into(), 7, ChartBucket::Shared),
        ChartTabSpec::new(GROUP.into(), 100_000, ChartBucket::Shared),
        ChartTabSpec::new(GROUP.into(), 100_001, ChartBucket::Shared),
    ];
    specs[0].orderbook_enabled = Some(false);
    specs[1].show_zone = Some(false);
    specs[2].orderbook_enabled = Some(false);
    for spec in &mut specs[2..] {
        spec.custom_coins = Some(vec![(1, "XALPHA".into())]);
    }
    assert!(chart_persist::save_all(&specs));
}

/// One group window over the stores its presets write to, with a dock per mode.
struct Terminal {
    layout: WindowLayout,
    docks: DockMap,
    shared: Option<StoredAutoDock>,
    detects: DetectViewFile,
    specs: Vec<ChartTabSpec>,
    state: PresetState,
    manual: Stage,
    auto: Stage,
}

/// The stores as startup reads them.
type Loaded = (
    WindowLayout,
    DockMap,
    Option<StoredAutoDock>,
    DetectViewFile,
    Vec<ChartTabSpec>,
    PresetState,
);

/// Run the startup loaders in their real order.
fn load() -> Loaded {
    let mut layout = WindowLayout::load(moon_core::config::profile_age());
    let specs = chart_persist::load_all();
    let (docks, windows) = window_state_persist::load_all();
    let shared = auto_dock_persist::load().into_startup_state().topology;
    let detects = DetectViewFile::load();
    let presets = load_presets(
        &[GROUP.into()],
        &mut layout,
        &docks,
        shared.as_ref().map(|s| &s.topology),
        &detects,
        &specs,
        &windows,
        true,
    );
    assert!(presets.writable && !presets.dirty, "the journal is on disk");
    (layout, docks, shared, detects, specs, presets.state)
}

impl Terminal {
    /// Open the window on whatever the files hold.
    fn start(cx: &mut TestAppContext) -> Self {
        let (layout, docks, shared, detects, specs, state) = load();
        let stored = &docks[GROUP];
        let tree = topology::raw(&stored.dock, WINDOW);
        let host = [WINDOW[0], DOCK_HEIGHT];
        let manual = reopened_tree(cx, &tree, stored, host);
        // AUTO takes over the dock that MANUAL has built, with the tabs it shows.
        let auto = reopened_tree(cx, &tree, stored, host);
        let mut terminal = Self {
            layout,
            docks,
            shared,
            detects,
            specs,
            state,
            manual,
            auto,
        };
        terminal.enter_auto();
        for mode in MODES {
            terminal.measure(mode);
        }
        terminal
    }

    /// The dock of one mode, beside the side panel in AUTO.
    fn host(&self, mode: PresetMode) -> [f32; 2] {
        let rail = match mode {
            PresetMode::Manual => 0.,
            PresetMode::Auto => self.layout.auto_workspace_rail_width(),
        };
        [WINDOW[0] - rail, DOCK_HEIGHT]
    }

    /// Deliver the measured size, then finish the personal snapshot with it.
    fn measure(&mut self, mode: PresetMode) {
        let host = self.host(mode);
        self.stage(mode).resize(host);
        migration::measure_personal(&mut self.state, GROUP, mode, host);
    }

    fn stage(&mut self, mode: PresetMode) -> &mut Stage {
        match mode {
            PresetMode::Manual => &mut self.manual,
            PresetMode::Auto => &mut self.auto,
        }
    }

    /// Lay the shared dock out and select the one tab the profile remembers.
    fn enter_auto(&mut self) {
        let shared = self.shared.clone().expect("shared dock");
        self.auto.fit = DockFit::restored(&shared.shares);
        self.lay_auto(&shared, [0.; 2]);
        let tab = self.layout.auto_workspace_tab_by_group.get(GROUP);
        let tab = resolved_auto_workspace_tab(tab.map(String::as_str)).to_owned();
        let area = self.auto.area.clone();
        self.auto.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                assert!(dock.activate_panel_by_name(&tab, window, cx));
            });
        });
    }

    /// Replace the panels and sizes of the AUTO dock, keeping the live tabs.
    fn lay_auto(&mut self, shared: &StoredAutoDock, measured: [f32; 2]) {
        let mut tree = shared.topology.clone();
        self.auto.fit.fit_host(&mut tree, measured, WINDOW);
        let area = self.auto.area.clone();
        self.auto.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                let live = dock.topology_by_name(cx).panel_names();
                let mut missing = tree.panel_names();
                missing.retain(|name| !live.contains(name));
                let mut parked = Vec::new();
                crate::shell::workspace::park_omitted(dock, &tree, &mut parked, window, cx);
                dock.apply_topology_by_name(&tree, stand_ins(missing), window, cx);
            });
            let _ = window.draw(app);
        });
    }

    /// Save every store as a normal exit does.
    fn save(&mut self) {
        let area = self.manual.area.clone();
        let dump = self.manual.visual.update(|_, app| area.read(app).dump(app));
        let fit = &self.manual.fit;
        let stored = self.docks.get_mut(GROUP).expect("dock");
        stored.store(dump, Some(fit));
        assert!(dock_persist::save_all_to_path(
            &self.docks,
            &paths::docks_path()
        ));
        let live = self.auto.topology();
        assert!(auto_dock_persist::save(&StoredAutoDock {
            topology: self.auto.fit.preferred_topology(live),
            shares: self.auto.fit.shares(),
        }));
        assert!(self.layout.save() && chart_persist::save_all(&self.specs) && self.state.save());
    }

    /// Read every section through its own reader, as the preset glue does.
    fn capture(&mut self, mode: PresetMode) -> Sections {
        let host = self.host(mode);
        let (stage, state) = match mode {
            PresetMode::Manual => (&mut self.manual, &self.state),
            PresetMode::Auto => (&mut self.auto, &self.state),
        };
        let area = stage.area.clone();
        let dump = stage.visual.update(|_, app| area.read(app).dump(app));
        let mut dock =
            PresetCx::capture_dock(dump, Some(&stage.fit), host, state, GROUP, mode, &[])
                .expect("capture");
        if mode == PresetMode::Auto {
            auto_dock::capture_rail(&mut dock, self.layout.auto_workspace_rail_width());
        }
        Sections::from([
            (dock_key(mode).into(), dock),
            ("mode".into(), json!(mode)),
            (
                "lite".into(),
                json!(LiteSectionPayload {
                    cfg: lite::resolve(self.layout.lite_for(GROUP)),
                    silence_hidden_hotkeys: self.layout.lite_silences(GROUP),
                }),
            ),
            ("detects".into(), json!(self.detects.group(GROUP))),
            (
                "columns".into(),
                json!(columns::saved(&self.layout, GROUP, self.docks.get(GROUP))),
            ),
            (
                "chart_tabs".into(),
                json!(chart_tabs::saved(GROUP, &self.specs)),
            ),
            (
                "chart_view".into(),
                json!(chart_view::saved(GROUP, &self.layout, &self.specs)),
            ),
        ])
    }

    /// Write each section to its own store and lay the dock out if the change carries one.
    fn apply(&mut self, mode: PresetMode, id: &PresetId, sections: &Sections) {
        let decode = |key: &str| sections.get(key).cloned();
        if let Some(value) = decode("lite") {
            let wanted: LiteSectionPayload = serde_json::from_value(value).expect("lite");
            let inherited = lite_section::inherits(&self.state, GROUP, id);
            self.layout
                .lite_silence_by_group
                .insert(GROUP.into(), wanted.silence_hidden_hotkeys);
            lite_section::restore(&mut self.layout, GROUP, wanted, inherited);
        }
        if let Some(value) = decode("detects") {
            let view = serde_json::from_value(value).expect("detects");
            self.detects.set_group(GROUP, view);
        }
        if let Some(value) = decode("columns") {
            let wanted: ColumnsSection = serde_json::from_value(value).expect("columns");
            columns::update(&mut self.layout, GROUP, &wanted);
            columns::store_order(&mut self.docks, GROUP, &wanted.orders.order);
        }
        if let Some(value) = decode("chart_view") {
            let mut view = serde_json::from_value(value).expect("charts");
            let tabs = chart_view::closed_tabs(GROUP, &self.layout, &self.specs);
            keep_shown(&mut view, tabs);
            update_closed(&mut self.specs, GROUP, &view);
        }
        let Some(value) = decode(dock_key(mode)) else {
            return;
        };
        let mut tree: PresetTopology = serde_json::from_value(value).expect("dock");
        manual_dock::available(&mut tree, &[], mode == PresetMode::Auto);
        if mode == PresetMode::Manual {
            self.manual.install(&tree);
            return;
        }
        let host = self.host(mode);
        let (current, next) = (
            self.layout.auto_workspace_rail_width(),
            tree.auto_rail_width(),
        );
        let width = width_beside_rail(host[0], current, next, WINDOW[0], 1.);
        self.layout.auto_workspace_rail_width = Some(next);
        let shared = topology::pixels(tree.clone(), [width, host[1]]).into();
        self.lay_auto(&shared, host);
        self.auto.fit.remember_preset(&tree);
        let area = self.auto.area.clone();
        self.auto.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                manual_dock::activate_layout(&tree, dock, window, cx);
            });
        });
        self.measure(mode);
    }

    /// Choose a preset the way the picker does.
    fn choose(&mut self, mode: PresetMode, id: &PresetId) {
        let captured = self.capture(mode);
        let plan = self
            .state
            .switch_plan(GROUP, mode, id, captured, |id| factory(mode, id));
        self.apply(mode, id, &plan.apply);
    }

    /// Leave one mode for the other, which keeps both docks.
    fn flip(&mut self, from: PresetMode, to: PresetMode) {
        let mut leaving = self.capture(from);
        leaving.retain(|key, _| key != "mode" && key != dock_key(from));
        let id = self.state.active(GROUP, from);
        self.state.remember(GROUP, &id, leaving);
        let id = self.state.active(GROUP, to);
        let sections = restored_sections(&self.state, GROUP, to, false, true);
        self.apply(to, &id, &sections);
    }

    /// What the user sees in one mode, every chart tab included.
    fn look(&mut self, mode: PresetMode) -> Value {
        let host = self.host(mode);
        let mut sections = self.capture(mode);
        let dock = sections.get_mut(dock_key(mode)).expect("dock");
        topology::effective(dock, host, &[], mode == PresetMode::Auto);
        merge_single_tabs(dock);
        let tabs: Vec<_> = chart_view::closed_tabs(GROUP, &self.layout, &self.specs)
            .into_iter()
            .map(|tab| json!(tab.view))
            .collect();
        json!({
            "sections": sections,
            "tabs": tabs,
            "rail": self.layout.auto_workspace_rail_width(),
        })
    }

    /// Check the selection and the picker's own comparison.
    fn assert_mine(&mut self, mode: PresetMode, at: &str) {
        let id = self.state.active(GROUP, mode);
        assert_eq!(id, mine(mode), "{at}");
        let (captured, host) = (self.capture(mode), self.host(mode));
        for (key, mut value) in captured {
            let project = |value: &mut Value| {
                topology::effective(value, host, &[], mode == PresetMode::Auto);
            };
            if key == dock_key(mode) {
                project(&mut value);
            }
            let mut state = self.state.clone();
            state.remember(GROUP, &id, Sections::from([(key.clone(), value.clone())]));
            let edited = state.edited_with(
                GROUP,
                &id,
                |id| factory(mode, id),
                |name, value| {
                    if name == dock_key(mode) {
                        project(value);
                    }
                },
            );
            assert!(!edited, "{at}: {mode:?} {key} is marked edited: {value}");
        }
    }
}

/// The live dock stores a strip of one panel as the panel itself once it is laid out again.
fn merge_single_tabs(node: &mut Value) {
    if node.get("kind") == Some(&json!("tabs"))
        && let Some([name]) = node["panels"].as_array().map(Vec::as_slice)
    {
        *node = json!({"kind":"panel", "name":name});
    }
    match node {
        Value::Array(items) => items.iter_mut().for_each(merge_single_tabs),
        Value::Object(fields) => fields.values_mut().for_each(merge_single_tabs),
        _ => {}
    }
}

fn dock_key(mode: PresetMode) -> &'static str {
    match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    }
}

fn mine(mode: PresetMode) -> PresetId {
    match mode {
        PresetMode::Manual => MINE_MANUAL.into(),
        PresetMode::Auto => MINE_AUTO.into(),
    }
}

/// The saved sizes and tabs reach the screen, and nothing waits to be applied over them.
fn assert_old_window(terminal: &mut Terminal) {
    let state = &terminal.state;
    assert!(state.pending_first_apply.is_empty() && !state.pending_auto_apply);
    assert!(!state.groups[GROUP].pending_manual_apply && !state.highlight_picker);
    let manual = terminal.look(PresetMode::Manual);
    let dock = &manual["sections"]["manual_dock"]["center"]["children"];
    assert_eq!(dock[1][0]["active"], "Log");
    let auto = terminal.auto.topology();
    let auto = serde_json::to_value(terminal.auto.fit.preferred_topology(auto)).expect("dock");
    assert_eq!(auto["center"]["sizes"], json!([null, 267.0]));
    assert_eq!(
        auto["center"]["items"][0]["sizes"],
        json!([null, 640.0, 500.0])
    );
    let manual = terminal.manual.topology();
    let manual = serde_json::to_value(terminal.manual.fit.preferred_topology(manual));
    assert_eq!(
        manual.expect("dock")["center"]["sizes"],
        json!([null, 267.0])
    );
    assert_eq!(terminal.layout.auto_workspace_rail_width(), RAIL);
}

/// Run a test body in its own data directory with a visual test context.
fn isolated(name: &str, body: impl FnOnce(&mut TestAppContext)) {
    in_own_data_dir(&format!("{}::{name}", module_path!()), || {
        body(&mut TestAppContext::single());
    });
}

/// Both modes open as they were, under "Mine", now and on the second start.
#[test]
fn an_older_profile_keeps_its_window_as_mine() {
    isolated("an_older_profile_keeps_its_window_as_mine", |cx| {
        write_older_profile();
        let mut first = Terminal::start(cx);
        assert_old_window(&mut first);
        for mode in MODES {
            first.assert_mine(mode, "first start");
        }
        // The files alone must bring the window back, without this process's state.
        let looks = MODES.map(|mode| first.look(mode));
        first.save();
        let mut second = Terminal::start(cx);
        assert_old_window(&mut second);
        for (mode, look) in MODES.into_iter().zip(looks) {
            second.assert_mine(mode, "second start");
            assert_eq!(second.look(mode), look, "{mode:?} after a restart");
        }
    });
}

/// Neither a mode flip, nor any ready preset, nor Reset changes what "Mine" returns to.
#[test]
fn an_older_window_survives_flips_trips_and_reset() {
    isolated("an_older_window_survives_flips_trips_and_reset", |cx| {
        write_older_profile();
        let mut terminal = Terminal::start(cx);
        let looks = MODES.map(|mode| terminal.look(mode));
        for (from, to) in [(MODES[0], MODES[1]), (MODES[1], MODES[0])] {
            terminal.flip(from, to);
            for (mode, look) in MODES.into_iter().zip(&looks) {
                assert_eq!(&terminal.look(mode), look, "{mode:?} after {from:?}");
                terminal.assert_mine(mode, "flipped");
            }
        }
        for (mode, look) in MODES.into_iter().zip(&looks) {
            for lap in ["first", "second"] {
                for preset in BUILTINS.iter().filter(|p| p.mode == mode) {
                    let at = format!("{lap} return from {}", preset.id.0);
                    terminal.choose(mode, &preset.id);
                    assert_ne!(&terminal.look(mode), look, "{at}: nothing was applied");
                    terminal.choose(mode, &mine(mode));
                    assert_eq!(&terminal.look(mode), look, "{at}");
                    terminal.assert_mine(mode, &at);
                }
            }
            // Edit through another preset's sections, then take the snapshot back.
            let other = BUILTINS.iter().find(|p| p.mode == mode).expect("built-in");
            terminal.apply(mode, &mine(mode), &factory(mode, &other.id));
            assert_ne!(&terminal.look(mode), look);
            let sections = terminal
                .state
                .reset(GROUP, &mine(mode), |id| factory(mode, id));
            terminal.apply(mode, &mine(mode), &sections);
            // The older files never recorded the second strip's tab, so any is right there.
            terminal.assert_mine(mode, "reset");
        }
    });
}

/// A window that is switched off during the upgrade is as old as the open ones.
#[test]
fn an_older_closed_group_is_captured_too() {
    isolated("an_older_closed_group_is_captured_too", |_| {
        write_older_profile();
        let (.., state) = load();
        assert_eq!(state.active(CLOSED, PresetMode::Manual).0, MINE_MANUAL);
        let (.., state) = load();
        assert!(state.baselines[CLOSED][&MINE_MANUAL.into()].contains_key("manual_dock"));
        assert!(!state.groups[CLOSED].pending_manual_apply);
    });
}

/// Without a saved MANUAL dock the window opens on the older default, which is "Mine" too.
#[test]
fn an_untouched_older_dock_is_not_edited() {
    isolated("an_untouched_older_dock_is_not_edited", |_| {
        assert!(WindowLayout::default().save());
        let (.., state) = load();
        let id = mine(PresetMode::Manual);
        assert_eq!(state.active(GROUP, PresetMode::Manual), id);
        let sections = state.resolved(GROUP, &id, |_| Sections::new());
        let home = &sections["manual_dock"]["center"]["children"][1][0];
        assert_eq!(home["active"], home["panels"][0]);
    });
}

/// A profile without any file still opens on the ready presets, and stays on them.
#[test]
fn a_new_profile_opens_on_classic_and_autopilot() {
    isolated("a_new_profile_opens_on_classic_and_autopilot", |_| {
        assert_eq!(PresetState::load(), LoadResult::Absent);
        for start in ["first", "second"] {
            let (layout, .., state) = load();
            for (mode, id) in MODES.into_iter().zip(["style_moonbot", "full_auto"]) {
                let expected = PresetId::builtin(id);
                assert_eq!(state.active(GROUP, mode), expected, "{start} start");
            }
            assert!(state.pending_first_apply.contains(GROUP) && state.pending_auto_apply);
            assert!(state.highlight_picker && state.baselines.is_empty());
            assert!(layout.save());
        }
    });
}
