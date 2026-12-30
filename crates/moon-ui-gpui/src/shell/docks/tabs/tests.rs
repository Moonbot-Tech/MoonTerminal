//! "+" and tab removal on the real MoonUI dock, filled with stand-ins of every panel.
//
// NOT `use super::*`: the glob would pull in the `gpui::test` macro, and `#[test]` would
// expand into itself (recursion limit).
use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Bounds, Context, Entity, EventEmitter, IntoElement, Modifiers, Pixels, Render,
    SharedString, Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
};
use moon_core::config::WorkspaceMode::{AutoTrading, Classic};
use moon_core::config::presets::{PresetId, PresetMode, PresetState, PresetTopology, Sections};
use moon_core::config::{Language, UiThemeMode};
use moon_ui::{
    DockArea, DockAreaState, DockEvent, DockTopologyByName, DockTopologyNode, MoonTheme, Panel,
    PanelEvent, PanelInfo, PanelState, PanelView, Root,
};

use super::{missing_tabs, offers_add, park_tab, removable, strip_of};
use crate::panels::registry::{DOCK_PANELS, home_ordered_names};
use crate::panels::tab_menu;
use crate::persistence::dock_persist::{DOCK_VERSION, StoredDock};
use crate::persistence::panel_meta::tab_label;
use crate::shell::docks::{DockOpenRequest, open_dock_panel, park_panel, take_parked_panel};
use crate::shell::presets::sections::manual_dock;
use crate::shell::presets::{DockFit, PresetCx, factory, topology};
use crate::window::group_window::GROUP_WINDOW_MIN_W;

const GROUP: &str = "GROUP_A";
/// The bottom strip of the Classic preset, as the dock names its elements.
const PLUS: &str = "tabs-test:center:split:1:split:2:add-tab";
const TABS: &str = "tabs-test:center:split:1:split:2:tabs";
const CHEVRON: &str = "tabs-test:center:split:1:split:2:overflow-host";
/// "+" on the coins, the mini chart and the charts of that preset.
const FOREIGN_PLUS: [&str; 3] = [
    "tabs-test:center:split:0:split:0:add-tab",
    "tabs-test:center:split:0:split:1:add-tab",
    "tabs-test:center:split:1:split:1:add-tab",
];
const MENU: &str = "tab-menu-add:menu:popup";
const FIRST_ROW: &str = "tab-menu-add:menu:popup:item:0";

/// A panel with its real tab label.
struct Tab(&'static str);

impl EventEmitter<PanelEvent> for Tab {}

impl Render for Tab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

impl Panel for Tab {
    fn panel_name(&self) -> &'static str {
        self.0
    }

    fn tab_name(&self, _: &gpui::App) -> Option<SharedString> {
        tab_label(self.0)
    }
}

/// Every panel a MANUAL preset can name.
fn panel_names() -> impl Iterator<Item = &'static str> {
    ["ChartTabs", "Detects", "DetectsStrip"]
        .into_iter()
        .chain(DOCK_PANELS.iter().map(|kind| kind.name))
}

/// The shipped dock of a ready MANUAL preset.
fn shipped(id: &PresetId) -> PresetTopology {
    let sections = factory(PresetMode::Manual, id);
    serde_json::from_value(sections["manual_dock"].clone()).expect("dock")
}

/// The strip that holds Orders: its tabs in order and the selected one.
fn bottom(state: &DockAreaState) -> (Vec<String>, String) {
    fn find(node: &PanelState) -> Option<&PanelState> {
        let tabs = matches!(node.info, PanelInfo::Tabs { .. });
        if tabs && node.children.iter().any(|tab| tab.panel_name == "Orders") {
            return Some(node);
        }
        node.children.iter().find_map(find)
    }
    let strip = find(&state.center).expect("bottom strip");
    let names: Vec<_> = strip
        .children
        .iter()
        .map(|tab| tab.panel_name.clone())
        .collect();
    let active = names[strip.info.active_index().expect("active tab")].clone();
    (names, active)
}

/// One window with a ready preset installed the way the Shell installs it.
struct Stage {
    dock: Entity<DockArea>,
    /// The Shell's `preset_hidden`.
    parked: Vec<Rc<dyn PanelView>>,
    fit: DockFit,
    extent: [f32; 2],
    id: PresetId,
    visual: VisualTestContext,
}

impl Stage {
    /// Open `id` at the group window's minimum width.
    fn open(cx: &mut TestAppContext, id: &PresetId) -> Self {
        cx.update(moon_ui::init);
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
                app,
            );
        });
        let extent = [GROUP_WINDOW_MIN_W, 760.];
        let mut dock = None;
        let window = cx.open_window(size(px(extent[0]), px(extent[1])), |window, cx| {
            let area = cx.new(|cx| DockArea::new("tabs-test", Some(DOCK_VERSION), window, cx));
            dock = Some(area.clone());
            Root::new(area, window, cx).bordered(false)
        });
        let parked = cx.update(|cx| {
            panel_names()
                .map(|name| Rc::new(cx.new(|_| Tab(name))) as Rc<dyn PanelView>)
                .collect()
        });
        let mut stage = Self {
            dock: dock.expect("dock"),
            parked,
            fit: DockFit::default(),
            extent,
            id: id.clone(),
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        stage.install(&shipped(id));
        stage
    }

    /// Install a preset's dock: applying the preset and "Reset" both end here.
    fn install(&mut self, tree: &PresetTopology) {
        let (dock, parked, extent) = (&self.dock, &mut self.parked, self.extent);
        self.fit = self.visual.update(|window, cx| {
            dock.update(cx, |dock, cx| {
                manual_dock::install(dock, cx, window, tree, extent, parked, |name| {
                    panic!("lost {name}")
                })
                .expect("installed")
            })
        });
        self.visual.run_until_parked();
    }

    fn dump(&mut self) -> DockAreaState {
        let dock = self.dock.clone();
        self.visual.update(|_, cx| dock.read(cx).dump(cx))
    }

    fn topology(&mut self) -> DockTopologyByName {
        let dock = self.dock.clone();
        self.visual
            .update(|_, cx| dock.read(cx).topology_by_name(cx))
    }

    fn missing(&mut self) -> Vec<&'static str> {
        missing_tabs(Classic, &self.topology().panel_names(), |_| false)
    }

    /// Serve a pick from the "+" of the bottom strip.
    fn add(&mut self, name: &'static str) {
        let strip = bottom(&self.dump()).0.into_iter().map(Into::into).collect();
        self.serve(name, strip);
    }

    /// Serve a pick from the "+" of `strip`.
    fn serve(&mut self, name: &'static str, strip: Vec<SharedString>) {
        let request = DockOpenRequest {
            group: GROUP.into(),
            name,
            strip: Some(strip),
        };
        let (dock, parked) = (&self.dock, &mut self.parked);
        self.visual.update(|window, cx| {
            let resume = |_: &mut Window, cx: &mut gpui::App| {
                take_parked_panel(parked, name, cx).expect("parked panel")
            };
            open_dock_panel(dock, &request, Classic, None, resume, window, cx);
        });
        let dock = self.topology();
        self.fit
            .tab_added(strip_of(&dock, name).expect("strip"), name);
        self.visual.run_until_parked();
    }

    /// Remove a tab the way the menu does.
    fn remove(&mut self, name: &str) -> PanelState {
        let (dock, parked) = (&self.dock, &mut self.parked);
        let state = self
            .visual
            .update(|window, cx| park_tab(dock, parked, name, window, cx));
        self.fit.tab_removed(name);
        self.visual.run_until_parked();
        state.expect("docked panel")
    }

    /// Fit the dock to a host of this height, as the Shell does after every layout change, and
    /// return the bottom strip's height.
    fn refit(&mut self, height: f32) -> f32 {
        let (dock, fit, extent) = (&self.dock, &mut self.fit, [self.extent[0], height]);
        self.visual.update(|window, cx| {
            dock.update(cx, |dock, cx| {
                manual_dock::refit(fit, dock, extent, window, cx)
            })
        });
        let DockTopologyNode::Split { items, .. } = self.topology().center else {
            panic!("columns")
        };
        let DockTopologyNode::Split { sizes, .. } = &items[1] else {
            panic!("chart column")
        };
        sizes[2].expect("strip height")
    }

    /// Whether the picker marks the preset as changed.
    fn edited(&mut self) -> bool {
        let dump = self.dump();
        let mut state = PresetState::default();
        state.group_mut(GROUP).active_manual = self.id.clone();
        let captured = PresetCx::capture_dock(
            dump,
            Some(&self.fit),
            self.extent,
            &state,
            GROUP,
            PresetMode::Manual,
            &[],
        )
        .expect("capture");
        let sections = Sections::from([("manual_dock".into(), captured)]);
        state.remember(GROUP, &self.id, sections);
        let extent = self.extent;
        state.edited_with(
            GROUP,
            &self.id,
            |id| factory(PresetMode::Manual, id),
            |key, value| {
                if key == "manual_dock" {
                    topology::effective(value, extent, &[], false);
                }
            },
        )
    }

    /// Bounds of a painted element, if any.
    fn painted(&mut self, selector: &'static str) -> Option<Bounds<Pixels>> {
        self.visual.update(|window, _| window.refresh());
        self.visual.run_until_parked();
        self.visual.debug_bounds(selector)
    }
}

/// A preset that hides a panel "+" does not list leaves the user with a full layout reset again.
#[gpui::test]
fn plus_lists_what_each_ready_preset_leaves_out(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    for (id, missing) in [
        ("style_moonbot", &["Alerts", "News"][..]),
        ("arbitrage", &["Alerts", "News"]),
        (
            "scalping",
            &["Assets", "Report", "Alerts", "News", "CoreStatus"],
        ),
    ] {
        assert_eq!(
            Stage::open(cx, &PresetId::builtin(id)).missing(),
            missing,
            "{id}"
        );
    }
}

/// Assets and Core status ship with Classic and Arbitrage, with Orders in front.
#[test]
fn classic_and_arbitrage_ship_five_bottom_tabs() {
    use moon_core::config::presets::PresetNode;
    fn strip(node: &PresetNode) -> Option<(&[String], Option<&str>)> {
        match node {
            PresetNode::Tabs { panels, active } if panels.iter().any(|name| name == "Orders") => {
                Some((panels, active.as_deref()))
            }
            PresetNode::Split { children, .. } => children.iter().find_map(|(node, _)| strip(node)),
            _ => None,
        }
    }
    for id in ["style_moonbot", "arbitrage"] {
        let dock = shipped(&PresetId::builtin(id));
        let (panels, active) = strip(&dock.center).expect("bottom strip");
        assert_eq!(
            panels,
            ["Orders", "Report", "Assets", "CoreStatus", "Log"],
            "{id}"
        );
        assert_eq!(active, Some("Orders"), "{id}");
    }
}

/// A detached panel offered by "+" would be docked twice, and AUTO keeps its own set of tabs.
#[test]
fn plus_skips_detached_panels_and_auto() {
    let docked = ["Orders", "Report", "ChartTabs"].map(String::from);
    let listed = |detached: &str| missing_tabs(Classic, &docked, |name| name == detached);
    assert_eq!(
        listed("News"),
        ["Assets", "Alerts", "CoreStatus", "Log"],
        "registry order without the detached panel"
    );
    assert!(listed("").contains(&"News"));
    assert!(missing_tabs(AutoTrading, &docked, |_| false).is_empty());
    let all: Vec<_> = home_ordered_names()
        .iter()
        .map(|n| (*n).to_owned())
        .collect();
    assert!(missing_tabs(Classic, &all, |_| false).is_empty());
}

/// "+" belongs to the ordinary tabs: never to the charts, the coins, the mini chart or the books.
#[test]
fn plus_shows_only_on_a_strip_with_an_ordinary_panel() {
    let strip = |names: &[&'static str]| -> Vec<SharedString> {
        names.iter().map(|name| (*name).into()).collect()
    };
    for name in home_ordered_names() {
        assert!(offers_add(&strip(&[*name]), || vec!["News"]), "{name}");
    }
    for name in panel_names().filter(|name| !home_ordered_names().contains(name)) {
        let ask = || panic!("{name}: the dock must not be walked for this strip");
        assert!(!offers_add(&strip(&[name]), ask), "{name}");
    }
    for name in ["ChartTabs", "Coins", "BtcMini", "ExchangeBooks"] {
        let ask = || panic!("{name}: an ordinary tab beside it changes nothing");
        assert!(!offers_add(&strip(&["Report", name]), ask), "{name}");
    }
    assert!(!offers_add(&strip(&["Orders"]), Vec::new), "nothing to add");
}

/// The pick lands behind the last tab and in front of the user, until nothing is left to add.
#[gpui::test]
fn picked_tab_ends_the_strip_and_is_selected(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    for id in ["style_moonbot", "arbitrage", "scalping"] {
        let mut stage = Stage::open(cx, &PresetId::builtin(id));
        for name in stage.missing() {
            let mut expected = bottom(&stage.dump()).0;
            expected.push(name.to_owned());
            stage.add(name);
            assert_eq!(
                bottom(&stage.dump()),
                (expected, name.to_owned()),
                "{id} {name}"
            );
        }
        assert!(stage.missing().is_empty(), "{id}");
    }
}

/// The strip can close between the click and the pick. The panel then joins the home strip.
#[gpui::test]
fn a_pick_for_a_closed_strip_goes_to_the_home_strip(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    let mut stage = Stage::open(cx, &PresetId::builtin("scalping"));
    stage.serve("News", vec!["Assets".into()]);
    let (names, active) = bottom(&stage.dump());
    assert_eq!(names, ["Orders", "Log", "News"]);
    assert_eq!(active, "News");
}

/// Rebuilding a removed panel would lose its filters and double its subscriptions. An older view
/// that a layout reset left parked must not come back in its place.
#[gpui::test]
fn a_removed_tab_returns_as_the_same_view(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    let mut stage = Stage::open(cx, &PresetId::builtin("style_moonbot"));
    let dock = stage.dock.clone();
    let docked_report = |stage: &mut Stage| {
        let report = stage.visual.update(|window, cx| {
            dock.update(cx, |dock, cx| dock.take_panel_by_name("Report", window, cx))
        });
        report.expect("docked Report")
    };
    let live = docked_report(&mut stage);
    stage.parked.push(live.clone());
    stage.add("Report");
    let stale: Rc<dyn PanelView> = Rc::new(stage.visual.update(|_, cx| cx.new(|_| Tab("Report"))));
    stage.parked.push(stale);

    assert_eq!(stage.remove("Report").panel_name, "Report");
    let names = bottom(&stage.dump()).0;
    assert_eq!(names, ["Orders", "Assets", "CoreStatus", "Log"]);
    assert_eq!(stage.missing(), ["Report", "Alerts", "News"]);
    let same_name = |stage: &mut Stage| -> Vec<Rc<dyn PanelView>> {
        let parked = stage.parked.clone();
        stage.visual.update(|_, cx| {
            let named = |panel: &Rc<dyn PanelView>| panel.panel_name(cx).as_ref() == "Report";
            parked.into_iter().filter(named).collect()
        })
    };
    let removed = same_name(&mut stage);
    assert_eq!(removed.len(), 1, "one view per panel");
    assert!(Rc::ptr_eq(&removed[0], &live), "the newest view stays");

    stage.add("Report");
    let names = bottom(&stage.dump()).0;
    assert_eq!(names, ["Orders", "Assets", "CoreStatus", "Log", "Report"]);
    assert!(same_name(&mut stage).is_empty());
    assert!(Rc::ptr_eq(&docked_report(&mut stage), &live));
}

/// A preset that hides a panel parks it too. An older view left by a layout reset must give way.
#[gpui::test]
fn a_preset_parks_the_newest_view(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    let mut stage = Stage::open(cx, &PresetId::builtin("style_moonbot"));
    let stale: Rc<dyn PanelView> = Rc::new(stage.visual.update(|_, cx| cx.new(|_| Tab("Report"))));
    let parked = &mut stage.parked;
    stage
        .visual
        .update(|_, cx| park_panel(parked, stale.clone(), cx));
    stage.install(&shipped(&PresetId::builtin("scalping")));
    let parked = &mut stage.parked;
    let report = stage
        .visual
        .update(|_, cx| take_parked_panel(parked, "Report", cx))
        .expect("parked Report");
    assert!(!Rc::ptr_eq(&report, &stale));
}

/// Nobody moved the divider, so the bottom row keeps its height and its share of the window.
#[gpui::test]
fn tab_edits_keep_the_height_of_the_bottom_row(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    let mut stage = Stage::open(cx, &PresetId::builtin("style_moonbot"));
    let (low, tall) = (stage.refit(800.), stage.refit(1200.));
    assert!(tall > low + 50., "the row follows the window: {low} {tall}");
    stage.add("News");
    assert_eq!(stage.refit(1200.), tall, "added tab");
    stage.remove("Report");
    assert_eq!(stage.refit(1200.), tall, "removed tab");
    assert_eq!(stage.refit(800.), low, "still a share of the window");
}

/// The Shell needs a live session, so pin the handoffs around the tested steps: the saved state of
/// a removed tab, its return, and the strip's height.
#[test]
fn shell_saves_and_restores_a_removed_tab() {
    let body = |source: &'static str, start: &str| {
        let (_, tail) = source.split_once(start).expect("method");
        tail.split_once("\n    }").expect("method end").0
    };
    let tabs = include_str!("../tabs.rs");
    let remove = body(tabs, "fn remove_tab(");
    for step in [
        "may_remove_tab(",
        "park_tab(",
        "&mut self.preset_hidden",
        "hidden.insert(",
        "dock_dirty = true",
        "tab_removed(",
    ] {
        assert!(remove.contains(step), "remove_tab lost {step}");
    }
    let drain = body(
        include_str!("../../workspace/window_sync.rs"),
        "fn drain_dock_open_requests(",
    );
    for step in [
        "hidden.remove(name)",
        "take_parked_panel(&mut self.preset_hidden, name",
        "info.as_ref()",
        "keep_strip_size(name",
    ] {
        assert!(drain.contains(step), "the request drain lost {step}");
    }
}

/// Without its last tab the strip and its "+" are gone, and only a full reset brings them back.
#[test]
fn only_an_ordinary_tab_with_company_is_removable() {
    let tabs = |names: &[&str]| DockTopologyNode::Tabs {
        names: names.iter().map(|name| (*name).to_owned()).collect(),
    };
    let dock = DockTopologyByName {
        center: DockTopologyNode::Split {
            horizontal: false,
            items: vec![
                tabs(&["ChartTabs", "Coins", "Report"]),
                tabs(&["Orders", "Log"]),
                tabs(&["News"]),
                DockTopologyNode::Panel {
                    name: "Assets".into(),
                },
            ],
            sizes: vec![None; 4],
        },
        bottom: Some(moon_ui::DockTopologySide {
            item: tabs(&["Alerts", "CoreStatus"]),
            size: 200.,
            open: true,
        }),
        ..Default::default()
    };
    for name in panel_names() {
        let expected = matches!(name, "Orders" | "Log" | "Report" | "Alerts" | "CoreStatus");
        assert_eq!(removable(Classic, name, &dock), expected, "{name}");
        assert!(!removable(AutoTrading, name, &dock), "{name} in AUTO");
    }
}

/// A custom button tab has no default position to offer through "+".
#[test]
fn a_button_panel_can_leave_a_strip_without_expanding_the_add_menu() {
    let dock = DockTopologyByName {
        center: DockTopologyNode::Tabs {
            names: vec!["Buttons".into(), "Report".into()],
        },
        ..Default::default()
    };
    assert!(removable(Classic, "Buttons", &dock));
    assert!(!removable(AutoTrading, "Buttons", &dock));
    assert!(!offers_add(&["Buttons".into()], || vec!["Report"]));
    assert!(!missing_tabs(Classic, &[], |_| false).contains(&"Buttons"));
}

/// An added or removed tab counts as an edit, and "Reset" returns the shipped set.
#[gpui::test]
fn tab_edits_mark_the_preset_and_reset_returns_the_shipped_set(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    for id in ["style_moonbot", "arbitrage", "scalping"] {
        let id = PresetId::builtin(id);
        let mut stage = Stage::open(cx, &id);
        let ready = bottom(&stage.dump());
        assert!(!stage.edited(), "{} untouched", id.0);

        stage.add("News");
        assert!(stage.edited(), "{} with an added tab", id.0);
        stage.install(&shipped(&id));
        assert_eq!(bottom(&stage.dump()), ready, "{}", id.0);
        assert!(!stage.edited(), "{} after a reset", id.0);

        stage.remove("Log");
        assert!(stage.edited(), "{} without a tab", id.0);
        stage.install(&shipped(&id));
        assert_eq!(bottom(&stage.dump()), ready, "{}", id.0);
    }
}

/// `docks.json` carries the user's set of tabs over a restart.
#[gpui::test]
fn the_users_tabs_survive_a_restart(cx: &mut TestAppContext) {
    crate::test_locale::warm();
    let mut stage = Stage::open(cx, &PresetId::builtin("style_moonbot"));
    stage.add("News");
    let removed = stage.remove("Report");
    let mut stored = StoredDock::from(stage.dump());
    stored.hidden.insert("Report".into(), removed);
    let json = serde_json::to_string(&stored).expect("saved");

    cx.update(|app| {
        for name in panel_names() {
            moon_ui::register_panel(app, name, move |_, _, _, cx| Rc::new(cx.new(|_| Tab(name))));
        }
    });
    let read: StoredDock = serde_json::from_str(&json).expect("read back");
    assert!(read.hidden.contains_key("Report"));
    let window = cx.add_window(|window, cx| DockArea::new("tabs-test", None, window, cx));
    let state = window
        .update(cx, |dock, window, cx| {
            dock.load(read.dock, window, cx).expect("restored");
            dock.dump(cx)
        })
        .expect("window");
    let (names, active) = bottom(&state);
    assert_eq!(names, ["Orders", "Assets", "CoreStatus", "Log", "News"]);
    assert_eq!(active, "News");
}

/// At the window's minimum width "+" stays whole between the tabs and the chevron, on no other
/// strip, and its menu adds the picked panel, in every language.
#[gpui::test]
fn plus_is_reachable_at_the_minimum_width_in_every_locale(cx: &mut TestAppContext) {
    for language in Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let at = language.code();
        let mut stage = Stage::open(cx, &PresetId::builtin("style_moonbot"));
        let dock = stage.dock.clone();
        let picked = Rc::new(RefCell::new(None));
        let _menu = stage.visual.update(|window, cx| {
            let weak = dock.downgrade();
            let missing = move |cx: &gpui::App| {
                let dock = weak.upgrade().expect("dock");
                let docked = dock.read(cx).topology_by_name(cx).panel_names();
                missing_tabs(Classic, &docked, |_| false)
            };
            let ask = missing.clone();
            dock.update(cx, |dock, cx| {
                let predicate = Rc::new(move |strip: &[SharedString], cx: &gpui::App| {
                    offers_add(strip, || ask(cx))
                });
                dock.set_add_tab_predicate(Some(predicate), cx);
            });
            let picked = picked.clone();
            window.subscribe(&dock, cx, move |_, event: &DockEvent, window, cx| {
                let DockEvent::AddTabRequested { panels, position } = event else {
                    return;
                };
                let (picked, strip) = (picked.clone(), panels.clone());
                let pick = move |name, _: &mut Window, _: &mut gpui::App| {
                    *picked.borrow_mut() = Some((name, strip.clone()));
                };
                tab_menu::open_missing(&missing(cx), *position, Rc::new(pick), window, cx);
            })
        });
        for name in ["Alerts", "News"] {
            let add = stage.painted(PLUS).expect("plus");
            let tabs = stage.painted(TABS).expect("tabs");
            let chevron = stage.painted(CHEVRON).expect("chevron");
            assert!(tabs.right() <= add.left(), "{at}: {tabs:?} {add:?}");
            assert!(add.right() <= chevron.left(), "{at}: {add:?} {chevron:?}");
            assert!(chevron.right() <= px(stage.extent[0]), "{at}: {chevron:?}");
            assert_eq!(add.size, chevron.size, "{at}: squeezed");
            for other in FOREIGN_PLUS {
                assert!(stage.painted(other).is_none(), "{at}: {other}");
            }

            stage
                .visual
                .simulate_click(add.center(), Modifiers::default());
            let row = stage.painted(FIRST_ROW).expect("menu row");
            stage
                .visual
                .simulate_click(row.center(), Modifiers::default());
            let (pick, strip) = picked.borrow_mut().take().expect("picked panel");
            assert_eq!(pick, name, "{at}");
            stage.serve(pick, strip);
            assert_eq!(bottom(&stage.dump()).1, name, "{at}");
            assert!(stage.painted(MENU).is_none(), "{at}: the menu must close");
        }
        assert!(stage.painted(PLUS).is_none(), "{at}: nothing left to add");
    }
}
