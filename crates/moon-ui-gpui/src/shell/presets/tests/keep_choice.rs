//! "Mine" is the user's own window: an upgrade, a restart and a trip to Autopilot keep it.

use gpui::TestAppContext;
use moon_core::config::presets::sections::{chart_view::ChartViews, columns::ColumnsSection};
use moon_core::config::presets::{
    BUILTIN_FULL_AUTO, LoadResult, MINE_AUTO, PresetId, PresetMode, PresetState, PresetTopology,
    Sections, codec,
};
use moon_core::config::{ChartBucket, ChartLabelsCfg, DetectViewFile, ProfileAge, WindowLayout};
use moon_ui::{DockTopologyByName, DockTopologyNode};
use serde_json::json;

use super::restart::{reopened, row, temp_file};
use super::strip::{Stage, shipped};
use crate::persistence::auto_dock_persist::{self, AutoDockLoad, StoredAutoDock};
use crate::persistence::chart_persist::ChartTabSpec;
use crate::persistence::dock_persist::{DockMap, StoredDock};
use crate::persistence::table_persist;
use crate::shell::presets::sections::{auto_dock, chart_view, columns, manual_dock};
use crate::shell::presets::{
    DockFit, PresetCx, boot_state, factory, migration, seed_charts, topology,
};
use crate::shell::workspace::width_beside_rail;

const GROUP: &str = "GROUP_A";
/// The whole window, chrome included.
const WINDOW: [f32; 2] = [1800., 1391.];
/// Height left for the dock.
const DOCK_HEIGHT: f32 = 1296.;
/// The user's own bottom row, side column and side panel.
const ROW: f32 = 241.5;
const COLUMN: f32 = 300.;
const RAIL: f32 = 420.;

/// Autopilot's panels in the user's own arrangement.
fn personal_dock() -> DockTopologyByName {
    DockTopologyByName {
        center: DockTopologyNode::Split {
            horizontal: false,
            items: vec![
                DockTopologyNode::Split {
                    horizontal: true,
                    items: vec![
                        DockTopologyNode::Tabs {
                            names: ["ChartTabs", "Report", "Assets", "Log", "Detects"]
                                .map(String::from)
                                .to_vec(),
                        },
                        DockTopologyNode::Panel {
                            name: "CoreStatus".into(),
                        },
                    ],
                    sizes: vec![None, Some(COLUMN)],
                },
                DockTopologyNode::Panel {
                    name: "Orders".into(),
                },
            ],
            sizes: vec![None, Some(ROW)],
        },
        left: None,
        right: None,
        bottom: None,
    }
}

/// Basis of the side column, if the layout has one.
fn column(node: &DockTopologyNode) -> Option<f32> {
    let DockTopologyNode::Split { items, .. } = node else {
        return None;
    };
    match items.first()? {
        DockTopologyNode::Split {
            horizontal: true,
            sizes,
            ..
        } => *sizes.last()?,
        _ => None,
    }
}

/// One AUTO window with the stores its presets write to.
struct Profile {
    stage: Stage,
    layout: WindowLayout,
    docks: DockMap,
    specs: Vec<ChartTabSpec>,
    state: PresetState,
    shared: StoredAutoDock,
}

/// Everything a trip must bring back.
#[derive(Debug, PartialEq)]
struct Look {
    row: f32,
    column: Option<f32>,
    rail: f32,
    charts: ChartViews,
    columns: ColumnsSection,
}

impl Profile {
    /// Start the version with presets on a profile that has none yet.
    fn upgraded(cx: &mut TestAppContext) -> Self {
        let mut layout = WindowLayout::default();
        layout.groups.insert(
            GROUP.into(),
            serde_json::from_value(json!({"x":0, "y":0, "w":1800, "h":1391})).expect("window"),
        );
        layout.auto_workspace_rail_width = Some(RAIL);
        for (base, keys) in [
            ("orders-table", ["core", "side"]),
            ("report-table-v2", ["buydate", "coin"]),
        ] {
            layout.table_visible_columns.insert(
                table_persist::ctx_id(base, false),
                keys.map(String::from).to_vec(),
            );
        }
        let mut labels = ChartLabelsCfg::default();
        labels.rows[0].name = "Row".into();
        let mut main = ChartTabSpec::new(GROUP.into(), 0, ChartBucket::Shared);
        main.chart_labels = Some(labels);
        main.orderbook_enabled = Some(false);
        let specs = vec![main];
        let dock = personal_dock();
        let docks = DockMap::default();
        let (mut state, _, _) = boot_state(
            LoadResult::Absent,
            ProfileAge::Established,
            &[GROUP.into()],
            &layout,
            &docks,
            Some(&dock),
            &DetectViewFile::default(),
        );
        assert!(seed_charts(&mut state, &layout, &specs));
        let sections = factory(PresetMode::Auto, &BUILTIN_FULL_AUTO.into());
        let tree = serde_json::from_value(sections["auto_dock"].clone()).expect("dock");
        let mut profile = Self {
            stage: Stage::open(cx, &tree, WINDOW),
            layout,
            docks,
            specs,
            state,
            shared: dock.into(),
        };
        profile.start();
        profile
    }

    /// Enter AUTO before the first layout, then receive the dock's measured size.
    fn start(&mut self) {
        self.stage.fit = DockFit::restored(&self.shared.shares);
        self.install([0.; 2]);
        self.save();
        self.measure();
    }

    /// Lay the shared dock out as every window does.
    fn install(&mut self, measured: [f32; 2]) {
        let mut tree = self.shared.topology.clone();
        self.stage.fit.fit_host(&mut tree, measured, WINDOW);
        let area = self.stage.area.clone();
        self.stage.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                dock.apply_topology_by_name(&tree, Vec::new(), window, cx);
                // The top tab of both the upgraded window and Autopilot.
                assert!(dock.activate_panel_by_name("Report", window, cx));
            });
            let _ = window.draw(app);
        });
    }

    /// The dock beside the current side panel.
    fn host(&self) -> [f32; 2] {
        [
            WINDOW[0] - self.layout.auto_workspace_rail_width(),
            DOCK_HEIGHT,
        ]
    }

    /// Deliver the dock's size and finish the personal snapshot with it.
    fn measure(&mut self) {
        let host = self.host();
        self.stage.resize(host);
        migration::measure_personal(&mut self.state, GROUP, PresetMode::Auto, host);
    }

    /// Write the shared layout beside its shares and read it back.
    fn save(&mut self) {
        let live = self.stage.topology();
        let stored = StoredAutoDock {
            topology: self.stage.fit.preferred_topology(live),
            shares: self.stage.fit.shares(),
        };
        let path = temp_file("mine");
        let text = auto_dock_persist::serialize(&stored).expect("serialize");
        std::fs::write(&path, text).expect("own file");
        let read = auto_dock_persist::load_from_path(&path);
        std::fs::remove_file(&path).expect("own file");
        let AutoDockLoad::Loaded(read) = read else {
            panic!("{read:?}")
        };
        self.shared = read;
    }

    /// Reopen the terminal with the saved files.
    fn restart(&mut self) {
        self.save();
        let journal = serde_json::from_value(json!(self.state)).expect("journal");
        (self.state, _, _) = boot_state(
            LoadResult::Loaded(journal),
            ProfileAge::Established,
            &[GROUP.into()],
            &self.layout,
            &self.docks,
            Some(&self.shared.topology),
            &DetectViewFile::default(),
        );
        self.start();
    }

    /// Capture the sections this trip may touch through their own readers.
    fn capture(&mut self) -> Sections {
        let area = self.stage.area.clone();
        let dump = self.stage.visual.update(|_, app| area.read(app).dump(app));
        let mut dock = PresetCx::capture_dock(
            dump,
            Some(&self.stage.fit),
            self.host(),
            &self.state,
            GROUP,
            PresetMode::Auto,
            &[],
        )
        .expect("capture");
        auto_dock::capture_rail(&mut dock, self.layout.auto_workspace_rail_width());
        Sections::from([
            ("auto_dock".into(), dock),
            (
                "chart_view".into(),
                json!(chart_view::saved(GROUP, &self.layout, &self.specs)),
            ),
            (
                "columns".into(),
                json!(columns::saved(&self.layout, GROUP, self.docks.get(GROUP))),
            ),
        ])
    }

    /// Choose a preset the way the picker does.
    fn choose(&mut self, id: &PresetId) {
        let captured = self.capture();
        let mode = PresetMode::Auto;
        let plan = self
            .state
            .switch_plan(GROUP, mode, id, captured, |id| factory(mode, id));
        self.apply(&plan.apply);
    }

    /// Write each valid section to its own store, then lay the window out again.
    fn apply(&mut self, sections: &Sections) {
        for (key, value) in sections {
            codec(key)
                .expect("codec")
                .validate(value, PresetMode::Auto)
                .unwrap_or_else(|error| panic!("{key}: {error}"));
        }
        if let Some(value) = sections.get("columns") {
            let wanted = serde_json::from_value::<ColumnsSection>(value.clone()).expect("columns");
            columns::update(&mut self.layout, GROUP, &wanted);
            columns::store_order(&mut self.docks, GROUP, &wanted.orders.order);
        }
        let view = serde_json::from_value(sections["chart_view"].clone()).expect("charts");
        crate::chart_tabs::presets::update_closed(&mut self.specs, GROUP, &view);

        let mut tree: PresetTopology =
            serde_json::from_value(sections["auto_dock"].clone()).expect("dock");
        manual_dock::available(&mut tree, &[], true);
        let host = self.host();
        let next = tree.auto_rail_width();
        let current = self.layout.auto_workspace_rail_width();
        let width = width_beside_rail(host[0], current, next, WINDOW[0], 1.);
        self.layout.auto_workspace_rail_width = Some(next);
        self.shared.topology = topology::pixels(tree.clone(), [width, host[1]]);
        self.install(host);
        self.stage.fit.remember_preset(&tree);
        self.save();
        self.measure();
    }

    /// Read what the user sees.
    fn look(&mut self) -> Look {
        let center = self.stage.topology().center;
        Look {
            row: row(&center).expect("bottom row"),
            column: column(&center),
            rail: self.layout.auto_workspace_rail_width(),
            charts: chart_view::saved(GROUP, &self.layout, &self.specs),
            columns: columns::saved(&self.layout, GROUP, self.docks.get(GROUP)),
        }
    }

    /// The picker's own comparison, on a copy that never keeps the capture.
    fn assert_untouched(&mut self, at: &str) {
        let id = self.state.active(GROUP, PresetMode::Auto);
        let (mut captured, host) = (self.capture(), self.host());
        let project = |value: &mut serde_json::Value| topology::effective(value, host, &[], true);
        project(captured.get_mut("auto_dock").expect("dock"));
        let mut state = self.state.clone();
        state.remember(GROUP, &id, captured);
        let edited = state.edited_with(
            GROUP,
            &id,
            |id| factory(PresetMode::Auto, id),
            |key, value| {
                if key == "auto_dock" {
                    project(value);
                }
            },
        );
        assert!(
            !edited,
            "{at}: {} is marked edited: {} over {}",
            id.0,
            json!(state.auto_memory.get(&id)),
            json!(state.auto_baselines.get(&id))
        );
    }
}

/// Compare two looks. Only the dock's pixels pass through fractions.
fn assert_same(live: Look, expected: &Look, at: &str) {
    assert!(
        (live.row - expected.row).abs() < 0.01,
        "{at}: row {} instead of {}",
        live.row,
        expected.row
    );
    match (live.column, expected.column) {
        (Some(live), Some(expected)) => {
            assert!(
                (live - expected).abs() < 0.01,
                "{at}: column {live}, {expected}"
            )
        }
        (live, expected) => assert_eq!(live, expected, "{at}: column"),
    }
    let live = Look {
        row: expected.row,
        column: expected.column,
        ..live
    };
    assert_eq!(&live, expected, "{at}");
}

/// The upgrade knows the side panel's width, and Reset of "Mine" returns it.
#[gpui::test]
fn mine_keeps_the_side_panel_width_of_the_upgrade(cx: &mut TestAppContext) {
    let mut profile = Profile::upgraded(cx);
    let mine = PresetId::from(MINE_AUTO);
    let width = |sections: &Sections| {
        serde_json::from_value::<PresetTopology>(sections["auto_dock"].clone())
            .expect("dock")
            .auto_rail_width()
    };
    // The host has been measured by now.
    let sections = profile.state.auto_baselines[&mine].clone();
    assert_eq!(width(&sections), RAIL);
    profile.layout.auto_workspace_rail_width = Some(200.);
    profile.measure();
    let captured = profile.capture();
    profile.state.remember(GROUP, &mine, captured);
    let reset = profile.state.reset(GROUP, &mine, |_| Sections::new());
    assert_eq!(width(&reset), RAIL);
    profile.apply(&reset);
    assert_eq!(profile.look().rail, RAIL);
}

/// Pixels saved before shares existed stay pixels, and no share is taken from the window.
#[gpui::test]
fn the_first_start_keeps_the_row_of_an_older_auto_layout(cx: &mut TestAppContext) {
    let mut profile = Profile::upgraded(cx);
    for at in ["first start", "second start", "third start"] {
        let row = profile.look().row;
        assert!((row - ROW).abs() < 0.01, "{at}: {row}");
        for share in &profile.shared.shares {
            let extent = profile.host()[usize::from(!share.horizontal)];
            assert!(
                (share.fraction * extent - share.pixels).abs() < 0.01,
                "{at}: {:?} has {} of {extent} for {} px",
                share.panels,
                share.fraction,
                share.pixels
            );
        }
        profile.restart();
    }
}

/// The Manual dock is fitted only once it has a size, so its older rows were never at risk.
#[gpui::test]
fn an_older_manual_row_keeps_its_pixels_and_gets_the_docks_own_share(cx: &mut TestAppContext) {
    let host = [WINDOW[0], DOCK_HEIGHT];
    let mut stage = Stage::open(cx, &shipped("scalping"), host);
    let height = row(&stage.topology().center).expect("row");
    let area = stage.area.clone();
    let dump = stage.visual.update(|_, app| area.read(app).dump(app));
    let mut older = StoredDock::default();
    older.store(dump, None);
    assert!(older.shares.is_empty());
    let mut next = reopened(cx, "scalping", &older, host);
    let live = row(&next.topology().center).expect("row");
    assert!((live - height).abs() < 0.01, "{live}, expected {height}");
    let shares = next.fit.shares();
    let share = shares
        .iter()
        .find(|share| !share.horizontal && share.panels.iter().any(|name| name == "Orders"))
        .expect("share");
    assert!((share.fraction * DOCK_HEIGHT - height).abs() < 0.01);
}

/// Neither end of a trip changes, however often it is made and with a restart on the way.
#[gpui::test]
fn a_trip_between_mine_and_autopilot_changes_neither(cx: &mut TestAppContext) {
    let mut profile = Profile::upgraded(cx);
    let (mine, autopilot) = (PresetId::from(MINE_AUTO), BUILTIN_FULL_AUTO.into());
    let own = profile.look();
    assert_eq!((own.column, own.rail), (Some(COLUMN), RAIL));
    profile.assert_untouched("upgraded");
    profile.choose(&autopilot);
    let shipped = profile.look();
    assert!((shipped.row - own.row).abs() > 1. && shipped.rail != own.rail);
    assert!(shipped.charts != own.charts);
    profile.assert_untouched("first visit");
    for lap in 1..=3 {
        profile.choose(&mine);
        assert_same(profile.look(), &own, &format!("Mine, lap {lap}"));
        profile.assert_untouched(&format!("lap {lap}"));
        if lap == 2 {
            profile.restart();
            assert_same(profile.look(), &own, "Mine after a restart");
            profile.assert_untouched("restarted");
        }
        profile.choose(&autopilot);
        assert_same(profile.look(), &shipped, &format!("Autopilot, lap {lap}"));
        profile.assert_untouched(&format!("lap {lap}"));
    }
}
