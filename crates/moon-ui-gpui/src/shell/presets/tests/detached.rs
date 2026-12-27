//! A panel's place survives its own window, the picker, a restart and both resets.
//!
//! Every test drives a real group window over the application state, in a data directory of its own:
//! the detach and the close go through the native windows, and a restart reads the saved files.

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, WindowHandle, px, size};
use moon_core::config::presets::{
    MINE_MANUAL, PresetId, PresetMode, PresetNode, PresetTopology, codec, user,
};
use moon_core::config::{ChartTheme, DetectViewFile, WindowLayout, WorkspaceMode, paths};
use moon_ui::{DockTopologyByName, DockTopologyNode, PanelInfo, PanelState, Root};
use serde_json::json;

use crate::Backend;
use crate::persistence::dock_persist::{self, DOCK_VERSION};
use crate::persistence::{auto_dock_persist, chart_persist, window_state_persist};
use crate::shell::Shell;
use crate::shell::presets::{factory, topology};
use crate::startup::boot::load_presets;
use crate::test_support::fixtures;
use crate::window::detached;

/// The one group of a terminal without cores.
const GROUP: &str = "default";
const CLASSIC: &str = "style_moonbot";
/// Wide enough for every fixed column at its own size.
const WINDOW: [f32; 2] = [1900., 1000.];

/// One running terminal with one group window.
struct Terminal {
    backend: Entity<Backend>,
    shell: Entity<Shell>,
    window: WindowHandle<Root>,
    /// Dropped last: it checks that no entity outlives it.
    cx: TestAppContext,
}

impl Terminal {
    /// Start on whatever the data directory holds, in the order startup reads it.
    fn start() -> Self {
        let mut cx = TestAppContext::single();
        cx.update(moon_ui::init);
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(
                    moon_core::config::UiThemeMode::Light,
                    1.0,
                ),
                app,
            );
        });
        let mut layout = WindowLayout::load(moon_core::config::profile_age());
        layout
            .workspace_mode_by_group
            .entry(GROUP.into())
            .or_insert(WorkspaceMode::Classic);
        let (docks, windows) = window_state_persist::load_all();
        let auto = auto_dock_persist::load().into_startup_state().topology;
        let presets = load_presets(
            &[GROUP.into()],
            &mut layout,
            &docks,
            auto.as_ref().map(|stored| &stored.topology),
            &DetectViewFile::load(),
            &chart_persist::load_all(),
            &windows,
            true,
        );
        assert!(presets.writable);
        let backend = cx.update(|app| fixtures::backend(Vec::new(), app));
        backend.update(&mut cx, |b, _| {
            b.layout = layout;
            b.dock_states = docks;
            b.detached = windows;
            b.presets = presets.state;
            b.presets_writable = true;
            b.auto_dock_automatic_persistence_allowed = true;
        });
        cx.update(|app| dock_persist::register_panels(app, backend.clone(), 0.));
        let mut shell = None;
        let window = cx.open_window(size(px(WINDOW[0]), px(WINDOW[1])), |window, cx| {
            let (state, theme) = (backend.clone(), ChartTheme::default());
            let view = cx.new(|cx| Shell::new(state, GROUP.into(), None, 0., theme, window, cx));
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        backend.update(&mut cx, |b, cx| {
            b.group_windows.insert(GROUP.into(), window);
            cx.notify();
        });
        cx.update(|app| detached::respawn_all(&backend, app));
        let mut terminal = Self {
            cx,
            backend,
            shell: shell.expect("shell"),
            window,
        };
        terminal.settle();
        terminal
    }

    /// Deliver every deferred step and the frame that measures the dock.
    fn settle(&mut self) {
        for _ in 0..3 {
            // Restored panel windows open one per timer step.
            self.cx
                .executor()
                .advance_clock(std::time::Duration::from_millis(5));
            self.cx.run_until_parked();
            let mut visual = VisualTestContext::from_window(self.window.into(), &self.cx);
            visual.update(|window, _| window.refresh());
            visual.simulate_frame();
        }
        self.cx.run_until_parked();
    }

    /// Save the files a normal exit leaves behind and start again from them.
    fn restart(self) -> Self {
        self.backend.read_with(&self.cx, |b, _| {
            assert!(b.layout.save() && b.presets.save());
            assert!(dock_persist::save_all_to_path(
                &b.dock_states,
                &paths::docks_path()
            ));
            assert!(detached::save_all_to_path(
                &b.detached,
                &paths::detached_path()
            ));
        });
        drop(self);
        Self::start()
    }

    /// Act on the Shell inside its window.
    fn act<R>(
        &mut self,
        act: impl FnOnce(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        let shell = self.shell.clone();
        let result = self
            .window
            .update(&mut self.cx, |_, window, app| {
                shell.update(app, |shell, cx| act(shell, window, cx))
            })
            .expect("group window");
        self.settle();
        result
    }

    /// Choose a ready preset in the picker.
    fn choose(&mut self, id: &PresetId) {
        assert!(self.act(|shell, window, cx| {
            let mode = shell.applied_workspace_mode.into();
            shell.switch_preset(mode, id, window, cx)
        }));
    }

    /// Press "Reset panel layout" in Settings.
    fn reset_layout(&mut self) {
        self.backend
            .update(&mut self.cx, |b, cx| b.request_dock_layout_reset(cx));
        self.settle();
    }

    /// Double-click the panel's tab.
    fn detach(&mut self, name: &str) {
        self.act(|shell, _, cx| shell.defer_detach_panel(name.into(), false, cx));
        assert!(!self.docked(name) && self.is_open(name), "{name}");
    }

    /// Close the panel's own window as the user does.
    fn close(&mut self, name: &str) {
        let key = (GROUP.to_owned(), name.to_owned());
        let handle = self
            .backend
            .read_with(&self.cx, |b, _| b.detached_panel_windows[&key]);
        assert!(VisualTestContext::from_window(handle.into(), &self.cx).simulate_close());
        handle
            .update(&mut self.cx, |_, window, _| window.remove_window())
            .expect("panel window");
        self.settle();
        assert!(self.docked(name) && !self.is_open(name), "{name}");
    }

    /// Whether the panel has its own window.
    fn is_open(&self, name: &str) -> bool {
        self.backend
            .read_with(&self.cx, |b, _| b.is_detached(GROUP, name))
    }

    fn topology(&self) -> DockTopologyByName {
        let dock = self
            .shell
            .read_with(&self.cx, |shell, _| shell.dock.clone());
        dock.read_with(&self.cx, |dock, cx| dock.topology_by_name(cx))
    }

    fn docked(&self, name: &str) -> bool {
        self.topology().panel_names().iter().any(|own| own == name)
    }

    /// The live panel's saved state.
    fn panel(&self, name: &str) -> PanelState {
        fn find(node: &PanelState, name: &str) -> Option<PanelState> {
            if node.panel_name == name {
                return Some(node.clone());
            }
            node.children.iter().find_map(|child| find(child, name))
        }
        let dock = self
            .shell
            .read_with(&self.cx, |shell, _| shell.dock.clone());
        let dump = dock.read_with(&self.cx, |dock, cx| dock.dump(cx));
        find(&dump.center, name).expect("docked panel")
    }

    /// The dock section of a capture, and whether it marks the active preset as edited.
    fn capture(&mut self) -> (PresetTopology, bool) {
        let (mut sections, host, detached) = self.act(|shell, window, cx| {
            let host = shell.dock_extent.get();
            (
                shell.preset_snapshot(window, cx).expect("snapshot"),
                [host.width.into(), host.height.into()],
                shell.preset_detached(cx),
            )
        });
        let mode = self
            .shell
            .read_with(&self.cx, |shell, _| shell.applied_workspace_mode.into());
        let auto = mode == PresetMode::Auto;
        let key = if auto { "auto_dock" } else { "manual_dock" };
        let dock = sections.remove(key).expect("dock");
        let base = self.backend.read_with(&self.cx, |b, _| {
            let id = b.presets.active(GROUP, mode);
            b.presets
                .section_default(GROUP, &id, key, |id| factory(mode, id))
        });
        // The picker compares both at the size of this window.
        let [base, shown] = [base.expect("definition"), dock.clone()].map(|mut value| {
            topology::effective(&mut value, host, &detached, auto);
            value
        });
        let edited = !codec(key).expect("codec").equivalent(&base, &shown);
        (serde_json::from_value(dock).expect("layout"), edited)
    }

    fn assert_untouched(&mut self, at: &str) {
        let (dock, edited) = self.capture();
        assert!(!edited, "{at}: marked as edited: {}", json!(dock));
    }
}

/// Run a test body in its own data directory, with room for the whole window's first draw.
fn isolated(name: &str, body: fn()) {
    crate::test_locale::warm();
    fixtures::in_own_data_dir(&format!("{}::{name}", module_path!()), || {
        fixtures::on_visual_stack(body);
    });
}

/// Every slot must have the size it had, up to the rounding of the portable fractions.
fn assert_same(live: &DockTopologyByName, expected: &DockTopologyByName, at: &str) {
    fn same(a: &DockTopologyNode, b: &DockTopologyNode) -> bool {
        match (a, b) {
            (
                DockTopologyNode::Split {
                    horizontal,
                    items,
                    sizes,
                },
                DockTopologyNode::Split {
                    horizontal: axis,
                    items: others,
                    sizes: wanted,
                },
            ) => {
                horizontal == axis
                    && items.len() == others.len()
                    && items.iter().zip(others).all(|(a, b)| same(a, b))
                    && sizes.iter().zip(wanted).all(|(a, b)| match (a, b) {
                        (Some(a), Some(b)) => (a - b).abs() < 0.1,
                        (a, b) => a == b,
                    })
            }
            _ => a == b,
        }
    }
    assert!(
        same(&live.center, &expected.center),
        "{at}:\n{:?}\nexpected\n{:?}",
        live.center,
        expected.center
    );
}

/// Width of the column or slot that holds `name`, if it is sized.
fn width(node: &DockTopologyNode, name: &str) -> Option<f32> {
    let DockTopologyNode::Split {
        horizontal,
        items,
        sizes,
    } = node
    else {
        return None;
    };
    items.iter().zip(sizes).find_map(|(item, size)| {
        let own = DockTopologyByName {
            center: item.clone(),
            ..Default::default()
        };
        if !own.panel_names().iter().any(|panel| panel == name) {
            return None;
        }
        width(item, name).or(size.filter(|_| *horizontal))
    })
}

/// The reported loss: detach in Classic, visit Scalping, close the window there, come back.
#[test]
fn a_panel_closed_under_another_preset_is_back_in_its_own() {
    isolated(
        "a_panel_closed_under_another_preset_is_back_in_its_own",
        || {
            let mut terminal = Terminal::start();
            let classic = PresetId::builtin(CLASSIC);
            let before = terminal.topology();
            for name in ["Orders", "Report", "Coins", "BtcMini"] {
                terminal.assert_untouched("before");
                terminal.detach(name);
                terminal.assert_untouched(&format!("{name} detached"));
                terminal.choose(&PresetId::builtin("scalping"));
                assert!(!terminal.docked(name) && terminal.is_open(name));
                terminal.close(name);
                terminal.choose(&classic);
                assert_same(&terminal.topology(), &before, name);
                terminal.assert_untouched(&format!("{name} returned"));
            }
            // Still in its window, the panel stays out of the dock and keeps the slot.
            terminal.detach("Orders");
            terminal.choose(&PresetId::builtin("scalping"));
            terminal.choose(&classic);
            assert!(!terminal.docked("Orders"));
            terminal.close("Orders");
            assert_same(&terminal.topology(), &before, "closed at home");
            terminal.assert_untouched("closed at home");
        },
    );
}

/// The slot is on disk, so neither the detach nor the switch has to happen in the same session.
#[test]
fn a_detached_panels_place_survives_a_restart() {
    isolated("a_detached_panels_place_survives_a_restart", || {
        let mut terminal = Terminal::start();
        let before = terminal.topology();
        terminal.detach("Orders");
        terminal.detach("Coins");
        let mut terminal = terminal.restart();
        assert!(terminal.is_open("Orders") && !terminal.docked("Orders"));
        terminal.assert_untouched("restarted");
        terminal.choose(&PresetId::builtin("scalping"));
        let mut terminal = terminal.restart();
        terminal.close("Orders");
        terminal.close("Coins");
        terminal.choose(&PresetId::builtin(CLASSIC));
        assert_same(&terminal.topology(), &before, "after two restarts");
        terminal.assert_untouched("after two restarts");
    });
}

/// A partial flush can leave a dock file the preset journal does not know. The first detach after
/// that start is still the user's edit: the slot it leaves must be on record.
#[test]
fn a_first_detach_over_a_mismatched_dock_keeps_the_slot() {
    isolated(
        "a_first_detach_over_a_mismatched_dock_keeps_the_slot",
        || {
            let mut terminal = Terminal::start();
            // A tab the ready preset does not have: only the dock itself knows its slot.
            terminal.backend.update(&mut terminal.cx, |b, cx| {
                b.request_add_dock_tab(GROUP, "Alerts", vec!["Log".into()], cx);
            });
            terminal.settle();
            assert!(terminal.docked("Alerts"));
            let before = terminal.topology();
            let skips = |terminal: &Terminal| {
                terminal.backend.read_with(&terminal.cx, |b, _| {
                    b.presets.groups[GROUP].skip_manual_capture
                })
            };
            terminal.backend.update(&mut terminal.cx, |b, _| {
                let entry = b.presets.group_mut(GROUP);
                entry.applied_manual = entry.applied_manual.map(|hash| hash ^ 1);
                assert!(entry.applied_manual.is_some());
            });
            let mut terminal = terminal.restart();
            assert!(skips(&terminal), "the start must see the mismatch");
            terminal.detach("Alerts");
            let kept = terminal.capture().0.panel_names();
            assert!(kept.iter().any(|name| name == "Alerts"), "{kept:?}");
            terminal.choose(&PresetId::builtin("scalping"));
            terminal.choose(&PresetId::builtin(CLASSIC));
            terminal.close("Alerts");
            assert_same(&terminal.topology(), &before, "after the first detach");
        },
    );
}

/// A copy saved while the panel is away holds the panel too.
#[test]
fn save_as_keeps_a_detached_panel() {
    isolated("save_as_keeps_a_detached_panel", || {
        let mut terminal = Terminal::start();
        let before = terminal.topology();
        terminal.detach("Orders");
        let id = terminal.act(|shell, window, cx| {
            let sections = shell.preset_snapshot(window, cx).expect("snapshot");
            let mode = PresetMode::Manual;
            let copy = user::snapshot("Copy", mode, sections).expect("copy");
            let id = shell.backend.update(cx, |b, _| {
                b.presets
                    .add_user(&paths::user_presets_dir(), copy, &[], false)
                    .expect("file")
            });
            shell.adopt_copy(mode, &id, window, cx).expect("selected");
            id
        });
        terminal.assert_untouched("saved");
        terminal.choose(&PresetId::builtin("scalping"));
        terminal.close("Orders");
        terminal.choose(&id);
        assert_same(&terminal.topology(), &before, "the copy");
        terminal.assert_untouched("the copy");
    });
}

/// Dragging a divider while the panel is away changes the divider, not the panel's place.
#[test]
fn a_layout_edited_meanwhile_still_takes_the_panel_back() {
    isolated(
        "a_layout_edited_meanwhile_still_takes_the_panel_back",
        || {
            let mut terminal = Terminal::start();
            let before = terminal.topology();
            for name in ["Coins", "BtcMini", "Orders"] {
                terminal.detach(name);
            }
            let (dock, _) = terminal.capture();
            let names = |tree: &PresetTopology| {
                let mut names = tree.panel_names();
                names.sort();
                names
            };
            let shipped = factory(PresetMode::Manual, &PresetId::builtin(CLASSIC));
            let shipped = serde_json::from_value(shipped["manual_dock"].clone()).expect("dock");
            assert_eq!(names(&dock), names(&shipped));
            // Another tab in front is an edit too, so the layout is merged and not copied.
            terminal.act(|shell, window, cx| {
                let strip = shell.dock.update(cx, |dock, cx| {
                    let report = dock.take_panel_by_name("Report", window, cx).expect("tab");
                    dock.insert_panel_into_home_tabs(report, 9, &["Log"], window, cx)
                });
                assert!(strip);
            });
            for name in ["Coins", "Orders", "BtcMini"] {
                terminal.close(name);
            }
            let after = terminal.topology();
            assert_eq!(width(&after.center, "Coins"), Some(340.));
            let DockTopologyNode::Split { items, .. } = &after.center else {
                panic!("columns")
            };
            let DockTopologyNode::Split { items: old, .. } = &before.center else {
                panic!("columns")
            };
            assert_eq!(items[0], old[0], "the coin column");
            let DockTopologyNode::Split { items: rows, .. } = &items[1] else {
                panic!("rows")
            };
            let strip = ["Assets", "CoreStatus", "Log", "Orders", "Report"].map(String::from);
            assert_eq!(
                rows.last(),
                Some(&DockTopologyNode::Tabs {
                    names: strip.to_vec()
                })
            );
            assert!(terminal.capture().1, "the moved tab is the user's edit");
        },
    );
}

/// "Mine" is made from the dock alone, so an older profile's open panel window must be added.
#[test]
fn an_upgrade_keeps_the_place_of_a_detached_panel() {
    isolated("an_upgrade_keeps_the_place_of_a_detached_panel", || {
        let panel = |name: &str| PanelState {
            panel_name: name.into(),
            children: Vec::new(),
            info: PanelInfo::panel(json!({ "group": GROUP })),
        };
        let tabs = PanelState::new("tabs")
            .child(panel("Report"))
            .child(panel("Log"))
            .info(PanelInfo::tabs(0));
        let center = PanelState::new("stack")
            .child(panel("ChartTabs"))
            .child(tabs)
            .info(PanelInfo::stack(vec![0., 267.], false));
        let dock = moon_ui::DockAreaState {
            version: Some(DOCK_VERSION),
            center,
            ..Default::default()
        };
        let docks = [(GROUP.to_owned(), dock.into())].into_iter().collect();
        assert!(dock_persist::save_all_to_path(&docks, &paths::docks_path()));
        let mut layout = WindowLayout::default();
        layout.workspace_mode_by_group = [(GROUP.into(), WorkspaceMode::Classic)].into();
        layout
            .dock_tab_left
            .insert(format!("{GROUP}:Orders"), String::new());
        layout.dock_split_slot.insert(
            format!("{GROUP}:News"),
            serde_json::from_value(json!({
                "siblings": ["ChartTabs"], "slot_panels": ["ChartTabs"], "index": 1,
                "placement": 1, "size": 300.0
            }))
            .expect("slot"),
        );
        assert!(layout.save());
        let windows =
            ["Orders", "News"].map(|name| detached::DetachedSpec::new(GROUP.into(), name.into()));
        assert!(detached::save_all_to_path(
            &windows,
            &paths::detached_path()
        ));

        let mut terminal = Terminal::start();
        let mine = PresetId::from(MINE_MANUAL);
        assert_eq!(
            terminal.backend.read_with(&terminal.cx, |b, _| b
                .presets
                .active(GROUP, PresetMode::Manual)),
            mine
        );
        terminal.assert_untouched("upgraded");
        terminal.choose(&PresetId::builtin("scalping"));
        terminal.close("Orders");
        terminal.close("News");
        terminal.choose(&mine);
        let live = terminal.topology();
        assert_eq!(width(&live.center, "News"), Some(300.));
        let DockTopologyNode::Split { items, .. } = &live.center else {
            panic!("rows")
        };
        assert_eq!(
            items[1],
            DockTopologyNode::Tabs {
                names: ["Orders", "Report", "Log"].map(String::from).to_vec()
            }
        );
        terminal.assert_untouched("Mine");
    });
}

/// Coins and the mini chart stood in a column on the left, at its width.
#[test]
fn coins_and_the_mini_chart_return_to_their_column() {
    isolated("coins_and_the_mini_chart_return_to_their_column", || {
        let mut terminal = Terminal::start();
        let before = terminal.topology();
        for order in [["Coins", "BtcMini"], ["BtcMini", "Coins"]] {
            for name in order {
                terminal.detach(name);
            }
            // The first one out is the first one back, without its neighbour.
            for name in order {
                terminal.close(name);
            }
            assert_same(&terminal.topology(), &before, &format!("{order:?}"));
            terminal.assert_untouched("returned");
        }
        // Without a preset to ask, the remembered slot decides.
        terminal
            .backend
            .update(&mut terminal.cx, |b, _| b.presets_writable = false);
        for name in ["Coins", "BtcMini"] {
            terminal.detach(name);
            terminal.close(name);
            assert_same(&terminal.topology(), &before, name);
        }
    });
}

/// Settings opens the books at the ready presets' width, not over half of the chart.
#[test]
fn an_opened_panel_has_the_width_of_the_ready_presets() {
    isolated("an_opened_panel_has_the_width_of_the_ready_presets", || {
        use crate::presets::builtin::column_width;
        for (name, width) in [("ExchangeBooks", 398.), ("Coins", 340.), ("BtcMini", 340.)] {
            assert_eq!(column_width(name), Some(width), "{name}");
        }
        for kind in crate::panels::registry::DOCK_PANELS {
            let on_demand = kind.home_order.is_none();
            assert!(!on_demand || column_width(kind.name).is_some());
        }
        let mut terminal = Terminal::start();
        terminal.backend.update(&mut terminal.cx, |b, cx| {
            b.request_open_dock_panel(GROUP, "ExchangeBooks", cx);
        });
        terminal.settle();
        assert_eq!(
            width(&terminal.topology().center, "ExchangeBooks"),
            Some(398.)
        );
        // Scalping has no coin column, so there the panel falls back to the chart's side.
        terminal.choose(&PresetId::builtin("scalping"));
        terminal.backend.update(&mut terminal.cx, |b, cx| {
            b.request_open_dock_panel(GROUP, "Coins", cx);
        });
        terminal.settle();
        assert_eq!(width(&terminal.topology().center, "Coins"), Some(340.));
    });
}

/// Each preset has its own book style, so the window must not carry one into another.
#[test]
fn exchange_books_return_with_the_style_of_the_preset() {
    isolated("exchange_books_return_with_the_style_of_the_preset", || {
        const BOOKS: &str = "ExchangeBooks";
        let mut terminal = Terminal::start();
        let [arbitrage, scalping] = ["arbitrage", "scalping"].map(PresetId::builtin);
        terminal.choose(&arbitrage);
        let before = terminal.topology();
        terminal.detach(BOOKS);
        terminal.assert_untouched("detached");
        terminal.choose(&scalping);
        terminal.close(BOOKS);
        terminal.assert_untouched("closed under Scalping");
        terminal.choose(&arbitrage);
        assert_same(&terminal.topology(), &before, "Arbitrage");
        terminal.assert_untouched("Arbitrage");
        // A style picked in the window is the user's edit and stays.
        terminal.detach(BOOKS);
        let style = terminal.backend.read_with(&terminal.cx, |b, _| {
            b.preset_books[GROUP].upgrade().expect("open panel")
        });
        let ladder = Some(moon_core::config::BookKind::Ladder);
        style.update(&mut terminal.cx, |kind, cx| {
            *kind = ladder;
            cx.notify();
        });
        terminal.settle();
        terminal.close(BOOKS);
        let (dock, edited) = terminal.capture();
        assert!(edited && dock.exchange_books == ladder);
    });
}

/// "Reset panel layout" in Settings returns the preset the header names.
#[test]
fn the_layout_reset_restores_the_active_preset() {
    isolated("the_layout_reset_restores_the_active_preset", || {
        let mut terminal = Terminal::start();
        for mode in [WorkspaceMode::Classic, WorkspaceMode::AutoTrading] {
            terminal.backend.update(&mut terminal.cx, |b, cx| {
                b.set_workspace_mode(GROUP, mode, cx);
            });
            terminal.settle();
            let presets = match mode {
                WorkspaceMode::Classic => vec!["scalping", CLASSIC],
                WorkspaceMode::AutoTrading => vec!["full_auto"],
            };
            for name in presets {
                let id = PresetId::builtin(name);
                let active = |b: &Backend| b.presets.active(GROUP, mode.into());
                if terminal.backend.read_with(&terminal.cx, |b, _| active(b)) != id {
                    terminal.choose(&id);
                }
                let before = terminal.topology();
                terminal.act(|shell, window, cx| {
                    shell.dock.update(cx, |dock, cx| {
                        let log = dock.take_panel_by_name("Log", window, cx).expect("tab");
                        dock.add_panel(log, moon_ui::DockPlacement::Right, None, window, cx);
                    });
                });
                assert_ne!(terminal.topology(), before);
                assert!(terminal.capture().1, "{name}: edited");
                terminal.reset_layout();
                assert_same(&terminal.topology(), &before, name);
                assert!(terminal.topology().right.is_none(), "{name}");
                terminal.assert_untouched(name);
                assert_eq!(
                    terminal.backend.read_with(&terminal.cx, |b, _| active(b)),
                    id
                );
            }
        }
    });
}

/// × moves the living view to the home strip. A new one would lose filters and column order.
#[test]
fn closing_a_tab_keeps_the_panels_view() {
    isolated("closing_a_tab_keeps_the_panels_view", || {
        let mut terminal = Terminal::start();
        for name in ["Orders", "Alerts"] {
            if !terminal.docked(name) {
                terminal.backend.update(&mut terminal.cx, |b, cx| {
                    b.request_add_dock_tab(GROUP, "Alerts", vec!["Log".into()], cx);
                });
                terminal.settle();
            }
            // Replace the view with one restored from a state no new view has.
            let mut state = terminal.panel(name);
            let PanelInfo::Panel(fields) = &mut state.info else {
                panic!("panel state")
            };
            let changed = if name == "Orders" {
                fields["column_order"] = json!(["side", "core", "token"]);
                fields["coin"] = json!("XALPHA");
                fields["strategy_mask"] = json!("UNIT");
                fields["kind"] = json!(1);
                json!([fields["coin"], fields["strategy_mask"], fields["kind"]])
            } else {
                let order = fields["column_order"].as_array().cloned();
                let mut order = order
                    .filter(|order| !order.is_empty())
                    .unwrap_or_else(|| fields["columns"].as_array().cloned().expect("columns"));
                order.reverse();
                fields["column_order"] = json!(order);
                fields["column_order"].clone()
            };
            let kind = crate::panels::registry::find(name).expect("panel");
            terminal.act(|shell, window, cx| {
                let backend = shell.backend.clone();
                let view = kind.build_docked(&backend, GROUP, Some(&state.info), window, cx);
                shell.dock.update(cx, |dock, cx| {
                    dock.remove_panel_by_name(name, window, cx);
                    dock.insert_panel_into_home_tabs(view, 0, &["Log"], window, cx);
                });
            });
            terminal.act(|shell, _, cx| shell.defer_restore_closed_panel(name.into(), cx));
            assert!(terminal.docked(name));
            let PanelInfo::Panel(fields) = terminal.panel(name).info else {
                panic!("panel state")
            };
            let kept = if name == "Orders" {
                json!([fields["coin"], fields["strategy_mask"], fields["kind"]])
            } else {
                fields["column_order"].clone()
            };
            assert_eq!(kept, changed, "{name}");

            // A detached table has its own column order. Reopening it must not change
            // the columns waiting for this group in the dock.
            let detached = |terminal: &mut Terminal| {
                terminal
                    .act(|shell, window, cx| kind.build_detached(&shell.backend, GROUP, window, cx))
            };
            let first = if name == "Orders" { "token" } else { "coin" };
            {
                let panel = detached(&mut terminal);
                let (_, table) = panel.widths_reset.expect("table");
                table.update(&mut terminal.cx, |state, cx| {
                    state.column_order = vec![first.into(), "core".into()];
                    cx.notify();
                });
            }
            let before = fields["column_order"].clone();
            assert_ne!(before[0], first);
            terminal.detach(name);
            terminal = terminal.restart();
            terminal.close(name);
            let PanelInfo::Panel(fields) = terminal.panel(name).info else {
                panic!("panel")
            };
            assert_eq!(fields["column_order"], before);
            let panel = detached(&mut terminal);
            let (_, table) = panel.widths_reset.expect("table");
            table.read_with(&terminal.cx, |state, _| {
                assert_eq!(state.column_order[0].as_ref(), first)
            });
        }
        // An on-demand panel has no home strip, and the tooltip says so.
        terminal.act(|shell, _, cx| shell.defer_restore_closed_panel("Coins".into(), cx));
        assert!(!terminal.docked("Coins"));
    });
}

/// Every language names the three panels × removes, with the captions of their own tabs.
#[test]
fn the_close_tooltip_names_the_panels_it_removes() {
    crate::test_locale::warm();
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let tooltip = Shell::resolved_dock_control_tooltips().close.expect("text");
        for name in ["Coins", "BtcMini", "ExchangeBooks"] {
            let label = crate::persistence::panel_meta::tab_label(name).expect("label");
            assert!(tooltip.contains(label.as_ref()), "{tooltip}: {label}");
        }
    }
}

/// The merged layout must stay one the preset format accepts, whatever was dragged meanwhile.
#[test]
fn a_returning_slot_never_overfills_its_split() {
    let panel = |name: &str| PresetNode::Panel {
        name: name.into(),
        fixed_px: None,
        bare: false,
    };
    let row = |parts: &[(&str, Option<f32>)]| PresetTopology {
        center: PresetNode::Split {
            axis: moon_core::config::presets::Axis::Horizontal,
            fixed_px: None,
            children: parts
                .iter()
                .map(|(name, size)| (panel(name), *size))
                .collect(),
        },
        ..Default::default()
    };
    let live = row(&[("ChartTabs", Some(0.2)), ("Report", Some(0.8))]);
    let reference = row(&[
        ("ChartTabs", None),
        ("Orders", Some(0.4)),
        ("Report", Some(0.3)),
    ]);
    let kept = super::super::slots::keep(live, reference, &["Orders".into()], WINDOW);
    assert_eq!(kept.panel_names(), ["ChartTabs", "Orders", "Report"]);
    let PresetNode::Split { children, .. } = &kept.center else {
        panic!("row")
    };
    let total: f32 = children.iter().filter_map(|(_, size)| *size).sum();
    assert!(total <= 1.001, "{total}");
}
