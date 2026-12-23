//! The one-line detects strip keeps its own height on every path that rewrites a Manual dock.

use std::rc::Rc;

use gpui::{
    AppContext, Entity, InteractiveElement, IntoElement, Modifiers, MouseButton, Styled,
    TestAppContext, VisualTestContext, div, point, px, size,
};
use moon_core::config::presets::{
    PresetId, PresetMode, PresetNode, PresetState, PresetTopology, Sections,
};
use moon_ui::{DockArea, DockTopologyByName, DockTopologyNode, MoonDockPanel, PanelView};

use super::super::sections::manual_dock;
use super::super::{DockFit, PresetCx, factory};

/// Both built-in presets that carry the strip.
const PRESETS: [&str; 2] = ["style_moonbot", "arbitrage"];
/// Wide enough for every fixed slot at its preferred size.
const HOST: [f32; 2] = [1800., 960.];
/// The strip's height in both presets.
const STRIP: f32 = 26.;

/// One window's live dock with the refit order of the Shell's layout listener.
pub(super) struct Stage {
    pub(super) area: Entity<DockArea>,
    pub(super) visual: VisualTestContext,
    pub(super) fit: DockFit,
    pub(super) host: [f32; 2],
}

/// Stand-ins expose their painted slot and, like the real strip, draw no header.
pub(super) fn stand_ins(names: Vec<String>) -> Vec<Rc<dyn PanelView>> {
    names
        .into_iter()
        .map(|name| {
            Rc::new(
                MoonDockPanel::new(name.clone(), name.clone(), move |_, _| {
                    let selector = name.clone();
                    div()
                        .size_full()
                        .debug_selector(move || selector.clone())
                        .into_any_element()
                })
                .show_dock_header(false),
            ) as Rc<dyn PanelView>
        })
        .collect()
}

/// The shipped dock of a built-in preset.
pub(super) fn shipped(name: &str) -> PresetTopology {
    let sections = factory(PresetMode::Manual, &PresetId::builtin(name));
    serde_json::from_value(sections["manual_dock"].clone()).expect("dock")
}

/// Find a panel together with its slot's basis and the axis of its split.
fn slot(node: &DockTopologyNode, name: &str) -> Option<(bool, Option<f32>)> {
    let DockTopologyNode::Split {
        horizontal,
        items,
        sizes,
    } = node
    else {
        return None;
    };
    items.iter().zip(sizes).find_map(|(item, size)| match item {
        DockTopologyNode::Panel { name: panel } if panel == name => Some((*horizontal, *size)),
        _ => slot(item, name),
    })
}

/// Find the saved strip wherever the layout put it.
fn saved_strip(node: &PresetNode) -> Option<(Option<f32>, bool)> {
    match node {
        PresetNode::Panel {
            name,
            fixed_px,
            bare,
        } if name == "DetectsStrip" => Some((*fixed_px, *bare)),
        PresetNode::Split { children, .. } => children.iter().find_map(|(c, _)| saved_strip(c)),
        _ => None,
    }
}

/// Change the saved strip in place.
fn edit_strip(node: &mut PresetNode, height: Option<f32>, fraction: f32) {
    let PresetNode::Split { children, .. } = node else {
        return;
    };
    for (child, size) in children {
        if let PresetNode::Panel {
            name,
            fixed_px,
            bare,
        } = child
            && name == "DetectsStrip"
        {
            *fixed_px = height;
            *bare = height.is_some();
            *size = Some(fraction);
        }
        edit_strip(child, height, fraction);
    }
}

impl Stage {
    /// Open a window and install one layout as the preset picker does.
    pub(super) fn open(cx: &mut TestAppContext, tree: &PresetTopology, host: [f32; 2]) -> Self {
        cx.update(moon_ui::init);
        let mut area = None;
        let window = cx.open_window(size(px(host[0]), px(host[1])), |window, cx| {
            let dock = cx.new(|cx| DockArea::new("strip", None, window, cx));
            area = Some(dock.clone());
            moon_ui::Root::new(dock, window, cx)
        });
        let mut stage = Self {
            area: area.expect("dock"),
            visual: VisualTestContext::from_window(window.into(), cx),
            fit: DockFit::default(),
            host,
        };
        stage.install(tree);
        stage
    }

    /// Replace the installed layout.
    pub(super) fn install(&mut self, tree: &PresetTopology) {
        let mut tree = tree.clone();
        manual_dock::available(&mut tree, &[], false);
        let mut hidden = stand_ins(tree.panel_names());
        let (area, host) = (self.area.clone(), self.host);
        self.fit = self.visual.update(|window, app| {
            let fit = area.update(app, |dock, cx| {
                manual_dock::install(dock, cx, window, &tree, host, &mut hidden, |_| {
                    panic!("missing stand-in")
                })
                .expect("installed")
            });
            let _ = window.draw(app);
            fit
        });
    }

    /// Repeat the refit that follows every measured size and every finished drag.
    pub(super) fn refit(&mut self) {
        let (area, host, fit) = (self.area.clone(), self.host, &mut self.fit);
        self.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                manual_dock::refit(fit, dock, host, window, cx);
            });
            let _ = window.draw(app);
        });
    }

    /// Resize the native window.
    pub(super) fn resize(&mut self, host: [f32; 2]) {
        self.host = host;
        self.visual.simulate_resize(size(px(host[0]), px(host[1])));
        self.refit();
    }

    /// Apply a name-based layout, such as a restart's saved one.
    fn apply(&mut self, layout: &DockTopologyByName) {
        let area = self.area.clone();
        self.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                dock.apply_topology_by_name(layout, Vec::new(), window, cx);
            });
            let _ = window.draw(app);
        });
    }

    /// Drag the divider right below the strip.
    fn drag_strip(&mut self, by: f32) {
        self.drag_below("DetectsStrip", by);
    }

    /// Drag the divider right below a headerless panel, then refit as the Shell does.
    pub(super) fn drag_below(&mut self, panel: &'static str, by: f32) {
        let slot = self.visual.debug_bounds(panel).expect("panel");
        let handle = point(slot.center().x, slot.bottom() + px(4.));
        let (button, keys) = (MouseButton::Left, Modifiers::none());
        self.visual.simulate_mouse_down(handle, button, keys);
        self.visual.simulate_frame();
        let end = handle + point(px(0.), px(by));
        self.visual.simulate_mouse_move(end, button, keys);
        self.visual.simulate_frame();
        self.visual.simulate_mouse_up(end, button, keys);
        self.visual.simulate_frame();
        self.refit();
    }

    /// The live layout by panel name.
    pub(super) fn topology(&mut self) -> DockTopologyByName {
        let area = self.area.clone();
        self.visual
            .update(|_, app| area.read(app).topology_by_name(app))
    }

    /// Capture the dock for the preset memory.
    pub(super) fn capture(&mut self, name: &str) -> PresetTopology {
        let mut state = PresetState::default();
        state.group_mut("GROUP_A").active_manual = PresetId::builtin(name);
        let (area, host, fit) = (self.area.clone(), self.host, &self.fit);
        let value = self.visual.update(|_, app| {
            PresetCx::capture_dock(
                area.read(app).dump(app),
                Some(fit),
                host,
                &state,
                "GROUP_A",
                PresetMode::Manual,
                &[],
            )
        });
        serde_json::from_value(value.expect("capture")).expect("dock")
    }

    /// Check both the installed basis and the painted slot.
    fn assert_strip(&mut self, height: f32, at: &str) {
        let center = self.topology().center;
        let painted = self.visual.debug_bounds("DetectsStrip").expect("strip");
        let painted = painted.size.height;
        // The flat dock spends one pixel per side on its frame.
        assert!(
            (px(height - 2.)..=px(height)).contains(&painted),
            "{at}: painted {painted:?}, expected {height}, {center:?}"
        );
        assert_eq!(
            slot(&center, "DetectsStrip"),
            Some((false, Some(height))),
            "{at}"
        );
    }

    /// Check the other fixed slots at their preferred sizes.
    fn assert_fixed(&mut self, name: &str, at: &str) {
        let center = self.topology().center;
        let DockTopologyNode::Split { sizes, .. } = &center else {
            panic!("{at}: columns")
        };
        assert_eq!(sizes[0], Some(340.), "{at}: coin list");
        assert_eq!(
            slot(&center, "BtcMini"),
            Some((false, Some(205.))),
            "{at}: mini chart"
        );
        if name == "arbitrage" {
            assert_eq!(
                slot(&center, "ExchangeBooks"),
                Some((true, Some(398.))),
                "{at}: books"
            );
        }
    }
}

/// Resizes, a preset switch, a restart, AUTO and a second window never touch fixed slots.
#[gpui::test]
fn fixed_slots_survive_every_automatic_path(cx: &mut TestAppContext) {
    for name in PRESETS {
        let mut stage = Stage::open(cx, &shipped(name), HOST);
        stage.assert_strip(STRIP, name);
        stage.assert_fixed(name, name);
        for host in [[1100., 760.], [2576., 1408.], [900., 500.], HOST] {
            stage.resize(host);
            stage.assert_strip(STRIP, &format!("{name} resized to {host:?}"));
        }
        stage.assert_fixed(name, "resized back");

        let captured = stage.capture(name);
        assert_eq!(saved_strip(&captured.center), Some((Some(STRIP), true)));
        stage.install(&shipped("scalping"));
        stage.resize([1300., 800.]);
        stage.install(&captured);
        stage.assert_strip(STRIP, "another preset and back");
        stage.resize(HOST);
        stage.assert_strip(STRIP, "resized after the switch");
        stage.assert_fixed(name, "resized after the switch");

        let classic = {
            let area = stage.area.clone();
            stage
                .visual
                .update(|_, app| area.read(app).named_layout(app))
        };
        let area = stage.area.clone();
        let parked = stage.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                ["Coins", "BtcMini", "DetectsStrip", "ExchangeBooks"]
                    .into_iter()
                    .filter_map(|name| dock.take_panel_by_name(name, window, cx))
                    .collect::<Vec<_>>()
            })
        });
        stage.visual.update(|window, app| {
            area.update(app, |dock, cx| {
                dock.apply_named_layout(&classic, parked, window, cx);
            });
        });
        stage.refit();
        stage.assert_strip(STRIP, "AUTO and back");
        stage.assert_fixed(name, "AUTO and back");

        // A restart restores plain pixels and the saved shares.
        let saved = stage.topology();
        let mut restarted = Stage::open(cx, &shipped(name), HOST);
        restarted.apply(&saved);
        restarted.fit = DockFit::restored(&stage.fit.shares());
        restarted.refit();
        restarted.assert_strip(STRIP, "restart");
        restarted.resize([1300., 700.]);
        restarted.assert_strip(STRIP, "resized after a restart");

        let mut second = Stage::open(cx, &captured, [1280., 720.]);
        second.assert_strip(STRIP, "second window");
        second.resize(HOST);
        second.assert_fixed(name, "second window");
    }
}

/// MoonUI stops a divider at 112 px, so a one-pixel slip used to stretch the strip for good.
#[gpui::test]
fn a_slip_of_the_divider_leaves_the_strip_at_its_height(cx: &mut TestAppContext) {
    for name in PRESETS {
        for by in [1., 48., -10.] {
            let mut stage = Stage::open(cx, &shipped(name), HOST);
            stage.drag_strip(by);
            stage.assert_strip(STRIP, &format!("{name} dragged by {by}"));
            stage.assert_fixed(name, "after the slip");
            let captured = stage.capture(name);
            assert_eq!(saved_strip(&captured.center), Some((Some(STRIP), true)));
        }
    }
}

/// With Orders closed the same divider sizes the chart, and the strip used to take the rest.
#[gpui::test]
fn the_strip_stays_fixed_over_a_lone_chart(cx: &mut TestAppContext) {
    for name in PRESETS {
        let mut tree = shipped(name);
        tree.retain_panels(|panel| !crate::panels::registry::home_ordered_names().contains(&panel));
        let mut stage = Stage::open(cx, &tree, HOST);
        stage.drag_strip(1.);
        stage.assert_strip(STRIP, name);
        stage.resize([1800., 1300.]);
        stage.assert_strip(STRIP, "taller window");
        stage.drag_strip(200.);
        let center = stage.topology().center;
        let (_, height) = slot(&center, "DetectsStrip").expect("strip");
        let height = height.expect("own height");
        assert!((height - 226.).abs() <= 6., "{height}");
        stage.resize(HOST);
        stage.assert_strip(height, "own height in a shorter window");
    }
}

/// An imported split that sizes every slot must not hand a taller window's space to the strip.
#[gpui::test]
fn the_strip_never_flexes_when_every_slot_has_a_size(cx: &mut TestAppContext) {
    let mut stage = Stage::open(cx, &shipped("arbitrage"), HOST);
    let mut layout = stage.topology();
    let DockTopologyNode::Split { items, .. } = &mut layout.center else {
        panic!("columns")
    };
    let DockTopologyNode::Split { sizes, .. } = &mut items[1] else {
        panic!("chart column")
    };
    *sizes = vec![Some(STRIP), Some(HOST[1] - STRIP - 312.), Some(300.)];
    stage.apply(&layout);
    stage.refit();
    stage.assert_strip(STRIP, "every slot sized");
    stage.resize([1800., 1300.]);
    stage.assert_strip(STRIP, "taller window");

    // The same split saved on a small screen and first opened in a taller window.
    let mut opened = Stage::open(cx, &shipped("arbitrage"), [1800., 1300.]);
    opened.apply(&layout);
    opened.fit = DockFit::restored(&stage.fit.shares());
    opened.refit();
    opened.assert_strip(STRIP, "restart in a taller window");
}

/// A height beyond the divider floor is a choice and outlives every automatic path.
#[gpui::test]
fn a_dragged_strip_height_stays_the_users(cx: &mut TestAppContext) {
    for name in PRESETS {
        let mut stage = Stage::open(cx, &shipped(name), HOST);
        stage.drag_strip(150.);
        let center = stage.topology().center;
        let (_, height) = slot(&center, "DetectsStrip").expect("strip");
        let height = height.expect("own height");
        assert!((height - 176.).abs() <= 6., "{height}");
        let captured = stage.capture(name);
        stage.resize([1400., 800.]);
        stage.assert_strip(height, "resized");
        stage.install(&shipped("scalping"));
        stage.install(&captured);
        stage.assert_strip(height, "another preset and back");
    }
}

/// Layouts saved with the stretched strip recover when they are applied or refitted.
#[gpui::test]
fn a_saved_stretched_strip_recovers(cx: &mut TestAppContext) {
    for name in PRESETS {
        // The floor kept as a fixed size, and a strip whose fixed size was lost altogether.
        for (height, fraction) in [(Some(112.), 0.), (None, STRIP / HOST[1])] {
            let mut saved = shipped(name);
            edit_strip(&mut saved.center, height, fraction);
            let mut stage = Stage::open(cx, &saved, HOST);
            stage.assert_strip(STRIP, &format!("{name} saved as {height:?}"));
        }
    }
}

/// Losing the coin column reshapes the tree, yet the strip is still captured as a fixed slot.
#[gpui::test]
fn a_reshaped_dock_still_saves_a_fixed_strip(cx: &mut TestAppContext) {
    for name in PRESETS {
        let mut tree = shipped(name);
        tree.retain_panels(|panel| !matches!(panel, "Coins" | "BtcMini"));
        let mut stage = Stage::open(cx, &tree, HOST);
        let captured = stage.capture(name);
        assert_eq!(
            saved_strip(&captured.center),
            Some((Some(STRIP), true)),
            "{name}"
        );
        stage.install(&captured);
        stage.assert_strip(STRIP, name);
    }
}

/// The Shell saves the dock only after the refit has settled the finished drag.
#[test]
fn a_finished_drag_is_refitted_before_it_is_saved() {
    let listener = include_str!("../../init.rs")
        .split_once("DockEvent::LayoutChanged =>")
        .expect("layout")
        .1
        .split_once("diag::DOCK_DUMP)")
        .expect("dump");
    let auto_branch_end = listener.0.rfind("return;").expect("Auto branch");
    assert!(listener.0[auto_branch_end..].contains("this.refit_dock(window, cx);"));
    assert!(listener.1.contains("store_manual_edit("));
}

/// A switch between presets keeps the memory of the strip in the profile's own format.
#[test]
fn a_remembered_strip_matches_the_shipped_one() {
    for name in PRESETS {
        let id = PresetId::builtin(name);
        let mut state = PresetState::default();
        let mut saved = shipped(name);
        edit_strip(&mut saved.center, Some(112.), 0.);
        state.remember(
            "GROUP_A",
            &id,
            Sections::from([("manual_dock".into(), serde_json::json!(saved))]),
        );
        let sections = state.resolved("GROUP_A", &id, |id| factory(PresetMode::Manual, id));
        let mut tree: PresetTopology =
            serde_json::from_value(sections["manual_dock"].clone()).expect("dock");
        manual_dock::available(&mut tree, &[], false);
        assert_eq!(tree, shipped(name), "{name}");
    }
}
