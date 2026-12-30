//! Cached rows and user feedback without a live trading backend.

use super::{Action, Picker, PresetRefusal, Problem, RowKey, restore_notice, rows};
use moon_core::config::presets::sections::lite::LiteSectionPayload;
use moon_core::config::presets::{PresetId, PresetMode, PresetName, PresetState, Sections};

mod labels;
mod session;

/// A future panel must be reported even when only a secondary dock declares it.
#[test]
fn import_lists_unsupported_panels_from_every_dock() {
    use crate::shell::presets::tests::windows::separate;
    use moon_core::config::presets::{WindowsSection, user};
    for (mode, key) in [
        (PresetMode::Manual, "windows"),
        (PresetMode::Auto, "auto_windows"),
    ] {
        let set = WindowsSection {
            main: None,
            windows: vec![separate(1, &["Orders", "FuturePanel"])],
        };
        let p = user::snapshot(
            "Transfer",
            mode,
            Sections::from([(key.into(), serde_json::json!(set))]),
        )
        .unwrap();
        assert_eq!(super::skipped(&p), ["FuturePanel"]);
        if mode == PresetMode::Auto {
            let mut local = p;
            local.sections.insert(
                "windows".into(),
                serde_json::json!(WindowsSection {
                    main: None,
                    windows: vec![separate(2, &["OtherPanel"])]
                }),
            );
            assert_eq!(super::skipped(&local), ["FuturePanel", "OtherPanel"]);
        }
    }
}

/// Only an envelope newer than this reader can be repaired by upgrading.
#[test]
fn invalid_known_and_reserved_formats_report_file_damage() {
    use moon_core::config::presets::{PRESET_FORMAT_VERSION, PresetError};
    for version in 0..=PRESET_FORMAT_VERSION {
        assert!(matches!(
            Problem::import(PresetError::UnsupportedFormat(version)),
            Problem::File
        ));
    }
    assert!(matches!(
        Problem::import(PresetError::UnsupportedFormat(PRESET_FORMAT_VERSION + 1)),
        Problem::Version
    ));
}

/// Only personal rows follow display names, including the translated migration snapshot.
#[test]
fn picker_orders_builtins_before_the_personal_snapshot() {
    use moon_core::config::presets::{BUILTIN_FULL_AUTO, MINE_AUTO};

    let _locale = crate::test_locale::force("en");
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = PresetId::builtin("style_moonbot");
    let ids = |mode| {
        rows(state.clone(), "GROUP_A", mode, [1280., 720.], &[])
            .into_iter()
            .map(|row| row.id.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(PresetMode::Auto), [BUILTIN_FULL_AUTO, MINE_AUTO]);
    assert_eq!(
        ids(PresetMode::Manual),
        [
            "builtin.style_moonbot",
            "builtin.arbitrage",
            "builtin.scalping",
        ]
    );
    for name in ["Zulu", "alpha"] {
        state.users.push(
            moon_core::config::presets::user::snapshot(name, PresetMode::Auto, Sections::new())
                .expect("valid name"),
        );
    }
    let list = rows(state, "GROUP_A", PresetMode::Auto, [1280., 720.], &[]);
    assert_eq!(list[0].id.0, BUILTIN_FULL_AUTO);
    assert_eq!(list[1].name, "alpha");
    assert_eq!(list[2].id.0, MINE_AUTO);
    assert!(!list[2].own);
    assert_eq!(list[3].name, "Zulu");
}

/// Only an established group has a personal snapshot to restore.
#[test]
fn first_run_auto_picker_uses_the_profile_provenance() {
    use moon_core::config::{
        ProfileAge,
        presets::{BUILTIN_FULL_AUTO, MINE_AUTO, init_state},
    };
    let _locale = crate::test_locale::force("en");
    for age in [ProfileAge::FirstRun, ProfileAge::Established] {
        let state = init_state(None, age, &["GROUP_A".into()], |_, _| Sections::new());
        let list = rows(state, "GROUP_A", PresetMode::Auto, [1280., 720.], &[]);
        let ids = list.iter().map(|row| row.id.0.as_str()).collect::<Vec<_>>();
        if age == ProfileAge::FirstRun {
            assert_eq!(ids, [BUILTIN_FULL_AUTO]);
            assert!(list[0].active);
        } else {
            assert_eq!(ids, [BUILTIN_FULL_AUTO, MINE_AUTO]);
            assert!(list[1].active);
        }
    }
}

/// A fresh popup must explain its lock before a user attempts to change the selection.
#[test]
fn picker_refusal_precedes_any_action() {
    let picker = Picker::default();
    assert!(matches!(
        picker.problem(false, false),
        Some(Problem::Unavailable(PresetRefusal::ReadOnly))
    ));
    assert!(matches!(
        picker.problem(true, true),
        Some(Problem::Unavailable(PresetRefusal::OrderEdit))
    ));
    assert!(picker.problem(true, false).is_none());
}

/// Both shipped books must share the chart's vertical span or occupy a temporary narrow tab.
#[gpui::test]
fn factory_books_share_chart_height_and_fit_three_venues(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    for preset in crate::presets::builtin::BUILTINS.iter() {
        if let Some(value) = preset.sections.get("manual_dock") {
            let tree: moon_core::config::presets::PresetTopology =
                serde_json::from_value(value.clone()).expect("manual dock");
            if tree
                .panel_names()
                .iter()
                .any(|name| name == "ExchangeBooks")
            {
                for width in [260., 416., 520., 800., 1280.] {
                    installed_dock(cx, &preset.id, width);
                }
            }
        }
    }
}

/// The real 1100 by 760 layout must yield book width before crushing the chart.
#[gpui::test]
fn live4_arbitrage_at_1100_by_760(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    installed_dock_at(cx, &PresetId::builtin("arbitrage"), 1100., 760.);
}

/// Resize one live dock, keeping its panel instances and user geometry.
#[gpui::test]
fn arbitrage_refits_on_window_resize(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    installed_dock(cx, &PresetId::builtin("arbitrage"), 1440.);
}

/// Exercise the same installation and dump that supply the picker and Save As.
fn arbitrage_dock(
    cx: &mut gpui::TestAppContext,
) -> (moon_ui::DockAreaState, crate::shell::presets::DockFit) {
    installed_dock(cx, &PresetId::builtin("arbitrage"), 1280.)
}

/// Measure real content bounds including the dock's own border.
fn installed_dock(
    cx: &mut gpui::TestAppContext,
    id: &PresetId,
    width: f32,
) -> (moon_ui::DockAreaState, crate::shell::presets::DockFit) {
    installed_dock_at(cx, id, width, 720.)
}

/// Use actual window bounds for both prepaint and the preset installer.
fn installed_dock_at(
    cx: &mut gpui::TestAppContext,
    id: &PresetId,
    width: f32,
    height: f32,
) -> (moon_ui::DockAreaState, crate::shell::presets::DockFit) {
    use crate::persistence::dock_persist::DOCK_VERSION;
    use gpui::{AppContext, InteractiveElement, IntoElement, Styled, div, px, size};
    use moon_ui::{DockArea, MoonDockPanel, PanelView};
    use std::rc::Rc;

    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.0,
            ),
            app,
        )
    });
    let mut area = None;
    let window = cx.open_window(size(px(width), px(height)), |window, cx| {
        let dock = cx.new(|cx| DockArea::new("presets", Some(DOCK_VERSION), window, cx));
        area = Some(dock.clone());
        moon_ui::Root::new(dock, window, cx)
    });
    let area = area.expect("dock");
    let (dump, mut fit) = cx
        .update_window(window.into(), |_, window, cx| {
            let preset = super::factory(PresetMode::Manual, id);
            let mut tree = serde_json::from_value(preset["manual_dock"].clone()).expect("dock");
            assert!(
                super::manual_dock::available(&mut tree, &[], false)
                    .skipped
                    .is_empty()
            );
            let mut hidden: Vec<Rc<dyn PanelView>> = tree
                .panel_names()
                .into_iter()
                .map(|name| {
                    let selector = name.clone();
                    let header = name == "BtcMini";
                    Rc::new(
                        MoonDockPanel::new(name.clone(), name, move |_, _| {
                            div()
                                .size_full()
                                .debug_selector(|| selector.clone())
                                .into_any_element()
                        })
                        .show_dock_header(header),
                    ) as Rc<dyn PanelView>
                })
                .collect();
            area.update(cx, |dock, app| {
                let fit = super::manual_dock::install(
                    dock,
                    app,
                    window,
                    &tree,
                    [width, height],
                    &mut hidden,
                    |_| panic!("missing stand-in"),
                )
                .expect("installed");
                (dock.dump(app), fit)
            })
        })
        .expect("window");
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.update(|window, app| {
        let _ = window.draw(app);
    });
    let chart = visual.debug_bounds("ChartTabs").expect("chart");
    if width <= 800. {
        assert!(visual.debug_bounds("ExchangeBooks").is_none());
        assert!(chart.size.width >= px(width * 0.75), "{width}: {chart:?}");
        let pair = visual.update(|_, app| area.read(app).topology_by_name(app));
        let preferred = fit.preferred_topology(pair.clone());
        assert_ne!(preferred, pair);
        assert!(
            preferred
                .panel_names()
                .iter()
                .any(|name| name == "ExchangeBooks")
        );
        visual.update(|window, app| {
            area.update(app, |dock, cx| {
                assert!(dock.activate_panel_by_name("ExchangeBooks", window, cx));
            });
            let _ = window.draw(app);
        });
        let books = visual
            .debug_bounds("ExchangeBooks")
            .expect("reachable book tab");
        assert!(books.size.width >= px(132.) && books.size.width == chart.size.width);
        return (dump, fit);
    }
    let books = visual.debug_bounds("ExchangeBooks").expect("books");
    if height == 760. {
        assert!(chart.size.width >= px(638.), "{chart:?}");
        assert!(
            (px(252.)..=px(254.)).contains(&books.size.width),
            "{books:?}"
        );
    }
    assert_eq!(books.top(), chart.top());
    assert_eq!(books.bottom(), chart.bottom());
    assert!(
        chart.size.width >= px(if width >= 520. { 180. } else { 60. }),
        "{width} {chart:?}"
    );
    assert!(books.size.width >= px(132.), "{width} {books:?}");
    if width == 1280. && id == &PresetId::builtin("arbitrage") {
        assert!(
            (px(286.)..=px(288.)).contains(&books.size.width),
            "{books:?}"
        );
        assert!(chart.size.width >= px(638.), "{chart:?}");
    } else if width >= 1280. {
        assert!(
            (px(396.)..=px(398.)).contains(&books.size.width),
            "{books:?}"
        );
    }
    if id == &PresetId::builtin("scalping") {
        return (dump, fit);
    }
    if height == 1408. {
        let mut state = PresetState::default();
        state.group_mut("GROUP_A").active_manual = id.clone();
        for extent in [[1100., 760.], [width, height]] {
            visual.simulate_resize(size(px(extent[0]), px(extent[1])));
            let current = visual.update(|window, app| {
                area.update(app, |dock, cx| {
                    super::manual_dock::refit(&mut fit, dock, extent, window, cx);
                });
                let _ = window.draw(app);
                area.read(app).dump(app)
            });
            let moon_ui::PanelInfo::Stack { sizes, .. } = &current.center.children[1].info else {
                panic!("chart column");
            };
            assert!(
                (sizes[2] - 0.2 * extent[1]).abs() < 0.01,
                "{extent:?} {sizes:?}"
            );
            let captured = crate::shell::presets::PresetCx::capture_dock(
                current,
                Some(&fit),
                extent,
                &state,
                "GROUP_A",
                PresetMode::Manual,
                &[],
            )
            .expect("capture");
            state.remember(
                "GROUP_A",
                id,
                Sections::from([("manual_dock".into(), captured)]),
            );
            let list = rows(state.clone(), "GROUP_A", PresetMode::Manual, extent, &[]);
            assert!(!list.iter().find(|row| row.active).expect("active").edited);
        }
        assert_eq!(visual.debug_bounds("ChartTabs"), Some(chart));
        assert_eq!(visual.debug_bounds("ExchangeBooks"), Some(books));
    }
    if width == 1440. {
        let mut resize = |visual: &mut gpui::VisualTestContext, width: f32| {
            visual.simulate_resize(size(px(width), px(720.)));
            visual.update(|window, app| {
                area.update(app, |dock, cx| {
                    super::manual_dock::refit(&mut fit, dock, [width, 720.], window, cx)
                });
                let _ = window.draw(app);
            });
        };
        resize(&mut visual, 520.);
        let narrow_chart = visual.debug_bounds("ChartTabs").expect("resized chart");
        assert!(narrow_chart.size.width >= px(180.), "{narrow_chart:?}");
        resize(&mut visual, 260.);
        assert!(visual.debug_bounds("ExchangeBooks").is_none());
        assert!(visual.debug_bounds("ChartTabs").expect("chart").size.width >= px(190.));
        resize(&mut visual, width);
        assert_eq!(visual.debug_bounds("ExchangeBooks"), Some(books));
        assert_eq!(visual.debug_bounds("ChartTabs"), Some(chart));
    }
    let strip = visual.debug_bounds("DetectsStrip").expect("strip");
    let btc = visual.debug_bounds("BtcMini").expect("BTC");
    // The flat dock spends one pixel per side on its frame.
    assert!(
        (px(24.)..=px(26.)).contains(&strip.size.height),
        "{strip:?}"
    );
    assert_eq!(strip.origin.x, chart.origin.x);
    assert_eq!(strip.right(), books.right());
    assert!(strip.bottom() <= chart.origin.y && strip.bottom() <= books.origin.y);
    assert!((px(165.)..=px(177.)).contains(&btc.size.height), "{btc:?}");
    if width == 1440. {
        // A drag changes the right basis while the outer measurement remains constant.
        visual.update(|window, app| {
            area.update(app, |dock, cx| {
                let mut layout = dock.topology_by_name(cx);
                let moon_ui::DockTopologyNode::Split { sizes, .. } = &mut layout.center else {
                    panic!("root")
                };
                sizes[1] = Some(300.);
                dock.apply_topology_by_name(&layout, Vec::new(), window, cx);
                super::manual_dock::refit(&mut fit, dock, [width, 720.], window, cx);
            });
            let _ = window.draw(app);
        });
        assert!(
            visual
                .debug_bounds("ChartTabs")
                .expect("dragged chart")
                .size
                .width
                >= px(140.)
        );
        assert!(
            visual
                .debug_bounds("ExchangeBooks")
                .expect("dragged book")
                .size
                .width
                >= px(132.)
        );
    }
    (dump, fit)
}

/// A round trip through a smaller window must preserve both the painted and saved shares.
#[gpui::test]
fn live4_arbitrage_restores_bottom_share(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    installed_dock_at(cx, &PresetId::builtin("arbitrage"), 2576., 1408.);
}

/// Exercise the same resizable rail as Auto without connecting to a backend.
struct EdgeHost {
    dock: gpui::Entity<moon_ui::DockArea>,
    rail: Option<gpui::Entity<moon_ui::MoonResizableState>>,
}

impl gpui::Render for EdgeHost {
    /// Keep the synthetic panels at the same scale as the stored logical widths.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{IntoElement, ParentElement, Styled, div, px};
        use moon_ui::{moon_h_resizable, moon_resizable_panel};
        let Some(rail) = &self.rail else {
            return self.dock.clone().into_any_element();
        };
        moon_h_resizable("test-rail")
            .with_state(rail)
            .child(
                moon_resizable_panel()
                    .size(px(moon_core::config::AUTO_WORKSPACE_RAIL_WIDTH_DEFAULT))
                    .size_range(
                        px(moon_core::config::AUTO_WORKSPACE_RAIL_WIDTH_MIN)
                            ..px(moon_core::config::AUTO_WORKSPACE_RAIL_WIDTH_MAX),
                    )
                    .flex_none()
                    .child(div().size_full()),
            )
            .child(moon_resizable_panel().child(self.dock.clone()))
            .into_any_element()
    }
}

/// Drag every divider in each shipped layout, including the rail outside the Auto dock.
#[gpui::test]
fn live4_every_builtin_divider_marks_edited_and_resets(cx: &mut gpui::TestAppContext) {
    use crate::shell::presets::PresetCx;
    use gpui::{AppContext, InteractiveElement, IntoElement, Styled, div, point, px, size};
    use moon_core::config::{
        AUTO_WORKSPACE_RAIL_WIDTH_DEFAULT as DEFAULT, presets::PresetTopology,
    };
    use moon_ui::{DockArea, MoonDockPanel, PanelView};
    use std::rc::Rc;
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let extent = [1800., 960.];
    for (name, edges) in [
        (
            "style_moonbot",
            &["Coins", "CoinsBottom", "DetectsStrip", "ChartTabs"][..],
        ),
        (
            "arbitrage",
            &["Coins", "CoinsBottom", "DetectsStrip", "Books", "ChartTabs"],
        ),
        ("scalping", &["Books", "ChartTabs"]),
        ("full_auto", &["Report", "Rail"]),
    ] {
        let auto = name == "full_auto";
        let (mode, key) = if auto {
            (PresetMode::Auto, "auto_dock")
        } else {
            (PresetMode::Manual, "manual_dock")
        };
        let id = PresetId::builtin(name);
        let mut state = PresetState::default();
        if auto {
            state.active_auto = id.clone();
        } else {
            state.group_mut("GROUP_A").active_manual = id.clone();
        }
        let mut controls = None;
        let window = cx.open_window(
            size(
                px(extent[0] + if auto { DEFAULT } else { 0. }),
                px(extent[1]),
            ),
            |w, app| {
                let dock = app.new(|cx| DockArea::new("edges", None, w, cx));
                let rail = auto.then(|| app.new(|_| moon_ui::MoonResizableState::default()));
                controls = Some((dock.clone(), rail.clone()));
                let host = app.new(|_| EdgeHost { dock, rail });
                moon_ui::Root::new(host, w, app)
            },
        );
        let (area, rail) = controls.expect("controls");
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        let install = |visual: &mut gpui::VisualTestContext, sections: Sections| {
            let tree: PresetTopology =
                serde_json::from_value(sections[key].clone()).expect("preset");
            let mut hidden: Vec<Rc<dyn PanelView>> = tree
                .panel_names()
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
                .collect();
            visual.update(|w, app| {
                if let Some(rail) = &rail {
                    rail.update(app, |rail, cx| {
                        rail.resize_panel_silently(0, px(tree.auto_rail_width()), w, cx)
                    });
                }
                let fit = area.update(app, |dock, cx| {
                    super::manual_dock::install(dock, cx, w, &tree, extent, &mut hidden, |_| {
                        panic!("missing panel")
                    })
                    .expect("installed")
                });
                let _ = w.draw(app);
                fit
            })
        };
        let mut fit = install(&mut visual, super::factory(mode, &id));
        let capture = |visual: &mut gpui::VisualTestContext, fit: &_, state: &mut PresetState| {
            let mut value = visual.update(|_, app| {
                PresetCx::capture_dock(
                    area.read(app).dump(app),
                    Some(fit),
                    extent,
                    state,
                    "GROUP_A",
                    mode,
                    &[],
                )
                .expect("capture")
            });
            if let Some(rail) = &rail {
                let width = visual.update(|_, app| rail.read(app).sizes()[0].as_f32());
                crate::shell::presets::sections::auto_dock::capture_rail(&mut value, width);
            }
            state.remember("GROUP_A", &id, Sections::from([(key.into(), value)]));
            rows(state.clone(), "GROUP_A", mode, extent, &[])
                .into_iter()
                .find(|row| row.active)
                .expect("selected")
                .edited
        };
        assert!(!capture(&mut visual, &fit, &mut state), "{name} on install");
        let original = visual.update(|_, app| area.read(app).topology_by_name(app));
        for edge in edges {
            let (panel, horizontal) = match *edge {
                "Books" => ("ChartTabs", true),
                "Coins" => ("Coins", true),
                "CoinsBottom" => ("Coins", false),
                "Rail" => ("Report", true),
                panel => (panel, false),
            };
            let bounds = visual.debug_bounds(panel).expect("visible panel");
            let (handle, delta) = if *edge == "Rail" {
                (point(px(DEFAULT), px(300.)), point(px(48.), px(0.)))
            } else if horizontal {
                (
                    point(bounds.right() + px(4.), bounds.center().y),
                    point(px(48.), px(0.)),
                )
            } else {
                // A strip pulled no further than the divider floor returns to its own height.
                let delta = if panel == "DetectsStrip" { 120. } else { 48. };
                (
                    point(bounds.center().x, bounds.bottom() + px(4.)),
                    point(px(0.), px(delta)),
                )
            };
            let button = gpui::MouseButton::Left;
            let mods = gpui::Modifiers::none();
            visual.simulate_mouse_down(handle, button, mods);
            for step in [0.25, 1.] {
                visual.simulate_frame();
                visual.simulate_mouse_move(handle + delta * step, button, mods);
            }
            visual.simulate_mouse_up(handle + delta, button, mods);
            visual.simulate_frame();
            if *edge == "Rail" {
                let rail = rail.as_ref().expect("Auto rail");
                let width = visual.update(|_, app| rail.read(app).sizes()[0].as_f32());
                assert!((width - DEFAULT).abs() >= 40., "rail stayed at {width}");
            }
            visual.update(|w, app| {
                area.update(app, |dock, cx| {
                    super::manual_dock::refit(&mut fit, dock, extent, w, cx)
                })
            });
            assert!(
                capture(&mut visual, &fit, &mut state),
                "{name} {edge} at {handle:?}"
            );
            let reset = state.reset("GROUP_A", &id, |id| super::factory(mode, id));
            fit = install(&mut visual, reset);
            if let Some(rail) = &rail {
                assert_eq!(
                    visual.update(|_, app| rail.read(app).sizes()[0].as_f32()),
                    DEFAULT
                );
            }
            assert_eq!(
                visual.update(|_, app| area.read(app).topology_by_name(app)),
                original,
                "{name} {edge}"
            );
            assert!(
                !capture(&mut visual, &fit, &mut state),
                "{name} {edge} after reset"
            );
        }
        if auto {
            // A sibling can change the shared strip without a divider event here.
            for close in [false, true] {
                let mut layout = original.clone();
                let moon_ui::DockTopologyNode::Split { items, .. } = &mut layout.center else {
                    panic!("Auto stack");
                };
                let moon_ui::DockTopologyNode::Tabs { names } = &mut items[0] else {
                    panic!("Auto strip");
                };
                if close {
                    names.pop();
                } else {
                    names.swap(2, 3);
                }
                visual.update(|w, app| {
                    area.update(app, |dock, cx| {
                        crate::shell::workspace::park_omitted(
                            dock,
                            &layout,
                            &mut Vec::new(),
                            w,
                            cx,
                        );
                        dock.apply_topology_by_name(&layout, Vec::new(), w, cx);
                        assert_eq!(dock.topology_by_name(cx), layout);
                    });
                });
                assert!(capture(&mut visual, &fit, &mut state), "Auto close={close}");
                fit = install(
                    &mut visual,
                    state.reset("GROUP_A", &id, |id| super::factory(mode, id)),
                );
                assert!(!capture(&mut visual, &fit, &mut state));
            }
        }
        visual.update(|w, _| w.remove_window());
    }
}

/// A temporary fit must survive a switch without replacing the user's preferred sizes.
#[gpui::test]
fn narrow_arbitrage_capture_preserves_preferred_sizes(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    let id = PresetId::builtin("arbitrage");
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = id.clone();
    let (dump, fit) = installed_dock(cx, &id, 520.);
    let captured = crate::shell::presets::PresetCx::capture_dock(
        dump,
        Some(&fit),
        [520., 720.],
        &state,
        "GROUP_A",
        PresetMode::Manual,
        &[],
    )
    .expect("capture");
    assert_eq!(captured["center"]["children"][0][0]["fixed_px"], 340.0);
    state.remember(
        "GROUP_A",
        &id,
        Sections::from([("manual_dock".into(), captured)]),
    );
    for width in [520., 1280.] {
        let list = rows(
            state.clone(),
            "GROUP_A",
            PresetMode::Manual,
            [width, 720.],
            &[],
        );
        assert!(!list.iter().find(|row| row.active).expect("active").edited);
    }
}

/// A change of host height cannot change the remembered fraction of Orders.
#[gpui::test]
fn short_arbitrage_capture_preserves_orders_fraction(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    let mut state = PresetState::default();
    let id = PresetId::builtin("arbitrage");
    state.group_mut("GROUP_A").active_manual = id.clone();
    let (mut dump, fit) = installed_dock(cx, &id, 1280.);
    let capture = |dump| {
        crate::shell::presets::PresetCx::capture_dock(
            dump,
            Some(&fit),
            [1280., 240.],
            &state,
            "GROUP_A",
            PresetMode::Manual,
            &[],
        )
        .expect("capture")
    };
    let sections = Sections::from([("manual_dock".into(), capture(dump.clone()))]);
    let moon_ui::PanelInfo::Stack { sizes, .. } = &mut dump.center.children[1].info else {
        panic!("right column")
    };
    sizes[2] = 120.;
    let edited = Sections::from([("manual_dock".into(), capture(dump))]);
    assert_eq!(chart_slots(&edited)[2][1], 0.5);
    assert_eq!(
        chart_slots(&sections)[2][1].as_f64().expect("fraction") as f32,
        0.2
    );
    let is_edited = |state: &PresetState, height| {
        rows(
            state.clone(),
            "GROUP_A",
            PresetMode::Manual,
            [1280., height],
            &[],
        )
        .into_iter()
        .find(|row| row.active)
        .expect("active")
        .edited
    };
    state.remember("GROUP_A", &id, sections);
    for height in [240., 500., 720.] {
        assert!(!is_edited(&state, height), "height {height}");
    }
    state.remember("GROUP_A", &id, edited);
    assert!(is_edited(&state, 500.));
}

/// Capture against the selected definition, including a previously saved user copy.
fn capture_dock(
    dump: &moon_ui::DockAreaState,
    state: &PresetState,
    fit: &crate::shell::presets::DockFit,
) -> Sections {
    let tree = crate::shell::presets::PresetCx::capture_dock(
        dump.clone(),
        Some(fit),
        [1280., 720.],
        state,
        "GROUP_A",
        PresetMode::Manual,
        &[],
    )
    .expect("capture");
    Sections::from([("manual_dock".into(), tree)])
}

/// Follow the chart column in the serialized preset, including its split sizes.
fn chart_slots(sections: &Sections) -> &serde_json::Value {
    &sections["manual_dock"]["center"]["children"][1][0]["children"]
}

/// A fresh installation is clean, while a move or a closed panel still enables Reset.
#[gpui::test]
fn arbitrage_picker_tracks_live_changes(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    let (dump, fit) = arbitrage_dock(cx);
    let id = PresetId::builtin("arbitrage");
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = id.clone();
    let mut edited = |dock: &moon_ui::DockAreaState| {
        state.remember("GROUP_A", &id, capture_dock(dock, &state, &fit));
        rows(
            state.clone(),
            "GROUP_A",
            PresetMode::Manual,
            [1280., 720.],
            &[],
        )
        .into_iter()
        .find(|row| row.active)
        .expect("active preset")
        .edited
    };
    assert!(!edited(&dump));
    let mut resized = dump.clone();
    let moon_ui::PanelInfo::Stack { sizes, .. } = &mut resized.center.children[0].info else {
        panic!("left column");
    };
    sizes[1] = 185.;
    assert!(edited(&resized));
    let mut wider = dump.clone();
    let moon_ui::PanelInfo::Stack { sizes, .. } = &mut wider.center.info else {
        panic!("root split");
    };
    sizes[0] = 390.;
    assert!(edited(&wider));
    let mut moved = dump.clone();
    moved.center.children[1].children.swap(0, 1);
    assert!(edited(&moved));
    let mut closed = dump.clone();
    closed.center.children[1].children[2].children.pop();
    assert!(edited(&closed));
    assert!(!edited(&dump));
    let moved = capture_dock(&moved, &state, &fit);
    let slots = chart_slots(&moved);
    assert_eq!(slots[1][0]["name"], "DetectsStrip");
    // The strip carries its own height along. The slot it left must not pass it on.
    assert_eq!(slots[1][0]["fixed_px"], 26.0);
    assert_eq!(slots[1][0]["bare"], true);
    assert!(slots[0][0].get("fixed_px").is_none());
    assert!(slots[0][0].get("bare").is_none());
}

/// A switched book survives Save As, including a return to a pre-style definition.
#[gpui::test]
fn exchange_books_selection_overrides_the_factory_on_capture(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    crate::test_locale::warm();
    use crate::panels::ExchangeBooksPanel;
    use moon_core::config::{
        BookKind,
        presets::{PresetTopology, parse_preset, to_json, user},
    };

    /// Follow the panel identity through splits and tab strips as the preset evolves.
    fn find_books(node: &mut moon_ui::PanelState) -> Option<&mut moon_ui::PanelState> {
        if node.panel_name == "ExchangeBooks" {
            return Some(node);
        }
        node.children.iter_mut().find_map(find_books)
    }

    let (mut dump, fit) = arbitrage_dock(cx);
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = PresetId::builtin("arbitrage");
    let books = find_books(&mut dump.center)
        .or_else(|| {
            [
                &mut dump.left_dock,
                &mut dump.right_dock,
                &mut dump.bottom_dock,
            ]
            .into_iter()
            .flatten()
            .find_map(|side| find_books(&mut side.panel))
        })
        .expect("Arbitrage preset must contain ExchangeBooks");
    let style = cx.new(|_| Some(BookKind::Bars));
    cx.update(|app| ExchangeBooksPanel::select_kind(&style, Some(BookKind::Ladder), app));
    *books = ExchangeBooksPanel::saved_state("GROUP_A", cx.update(|app| *style.read(app)));
    let sections = capture_dock(&dump, &state, &fit);
    let preset = user::snapshot("Copy", PresetMode::Manual, sections).expect("snapshot");
    let restored = parse_preset(&to_json(&preset)).expect("saved preset");
    let mut tree: PresetTopology =
        serde_json::from_value(restored.sections["manual_dock"].clone()).expect("dock");
    super::manual_dock::available(&mut tree, &[], false);
    assert_eq!(tree.exchange_books, Some(BookKind::Ladder));
    let other = cx.new(|_| Some(BookKind::Bars));
    cx.update(|app| {
        super::manual_dock::apply_book(&tree, &other, app);
        assert_eq!(*other.read(app), Some(BookKind::Ladder));
    });
    super::manual_dock::available(&mut tree, &["ExchangeBooks".into()], false);
    assert_eq!(tree.exchange_books, None);

    // The user's old file has no style. Capturing the untouched chart preference must leave Reset hidden.
    *find_books(&mut dump.center).expect("books") =
        ExchangeBooksPanel::saved_state("GROUP_A", None);
    let mut legacy = restored;
    legacy
        .sections
        .get_mut("manual_dock")
        .expect("dock")
        .as_object_mut()
        .expect("topology")
        .remove("exchange_books");
    let id = legacy.id.clone();
    state.users.push(legacy);
    state.group_mut("GROUP_A").active_manual = id.clone();
    state.remember("GROUP_A", &id, capture_dock(&dump, &state, &fit));
    let row = rows(
        state.clone(),
        "GROUP_A",
        PresetMode::Manual,
        [1280., 720.],
        &[],
    )
    .into_iter()
    .find(|row| row.active)
    .expect("user preset");
    assert!(!row.edited);

    // A retained ladder on a custom chart must yield to Arbitrage's explicit Depth choice.
    let arbitrage = PresetId::builtin("arbitrage");
    let factory = |id: &PresetId| super::factory(PresetMode::Manual, id);
    let mut remembered = factory(&arbitrage);
    let dock = remembered.get_mut("manual_dock").expect("dock");
    assert_eq!(dock["exchange_books"], "bars");
    dock["center"]["children"][0][0]["fixed_px"] = serde_json::json!(375);
    state.remember("GROUP_A", &arbitrage, remembered.clone());
    let plan = state.switch_plan(
        "GROUP_A",
        PresetMode::Manual,
        &arbitrage,
        Sections::new(),
        factory,
    );
    assert_eq!(
        plan["manual_dock"]["center"]["children"][0][0]["fixed_px"],
        375
    );
    let tree = serde_json::from_value(plan["manual_dock"].clone()).expect("destination");
    cx.update(|app| {
        super::manual_dock::apply_book(&tree, &other, app);
        assert_eq!(*other.read(app), Some(BookKind::Bars));
    });

    // A pinned copy restores its default even when the remembered layout omits the style.
    remembered
        .get_mut("manual_dock")
        .expect("dock")
        .as_object_mut()
        .expect("map")
        .remove("exchange_books");
    let mut definition = factory(&arbitrage);
    definition.get_mut("manual_dock").expect("dock")["exchange_books"] = serde_json::json!("bars");
    let copy = user::snapshot("Pinned", PresetMode::Manual, definition).expect("copy");
    let copy_id = copy.id.clone();
    state.users.push(copy);
    state.remember("GROUP_A", &copy_id, remembered);
    let plan = state.switch_plan(
        "GROUP_A",
        PresetMode::Manual,
        &copy_id,
        Sections::new(),
        factory,
    );
    assert_eq!(
        plan["manual_dock"]["center"]["children"][0][0]["fixed_px"],
        375
    );
    let tree = serde_json::from_value(plan["manual_dock"].clone()).expect("pinned dock");
    cx.update(|app| {
        ExchangeBooksPanel::select_kind(&other, Some(BookKind::Ladder), app);
        super::manual_dock::apply_book(&tree, &other, app);
        assert_eq!(*other.read(app), Some(BookKind::Bars));
    });
}

/// The saved definition and subsequent captures from it retain the strip's presentation.
#[gpui::test]
fn arbitrage_save_as_keeps_panel_options(cx: &mut gpui::TestAppContext) {
    use moon_core::config::presets::{parse_preset, to_json, user};
    let (dump, fit) = arbitrage_dock(cx);
    let mut state = PresetState::default();
    state.group_mut("GROUP_A").active_manual = PresetId::builtin("arbitrage");
    let saved = user::snapshot(
        "Copy",
        PresetMode::Manual,
        capture_dock(&dump, &state, &fit),
    )
    .expect("snapshot");
    let copy = parse_preset(&to_json(&saved)).expect("saved preset");
    let node = &chart_slots(&copy.sections)[0][0];
    assert_eq!(node["name"], "DetectsStrip");
    assert_eq!(node["fixed_px"], 26.0);
    assert_eq!(node["bare"], true);
    state.group_mut("GROUP_A").active_manual = copy.id.clone();
    state.users.push(copy);
    assert_eq!(capture_dock(&dump, &state, &fit), saved.sections);
}

/// Layout invalidation must repaint once without swallowing a click on the visible row.
#[test]
fn picker_regression_click_survives_eviction_but_not_catalogue_changes() {
    let key = RowKey::new(7, PresetMode::Manual, false);
    let mut picker = Picker {
        cached: Some((key, Vec::new())),
        ..Default::default()
    };
    let click = Action::Select(PresetId::builtin("arbitrage"));
    assert!(picker.invalidate());
    assert!(!picker.invalidate());
    assert!(key.accepts(&click, PresetMode::Manual, 7));
    assert!(!key.accepts(&click, PresetMode::Manual, 8));
    assert!(!key.accepts(&click, PresetMode::Auto, 7));
}

/// Rebuild real rows on the same catalogue revision, including when reverting an edit.
#[test]
fn picker_regression_live_edits_replace_cached_rows() {
    crate::test_locale::warm();
    let group = "GROUP_A";
    let id = PresetId::builtin("scalping");
    let mut state = PresetState::default();
    state.group_mut(group).active_manual = id.clone();
    let key = RowKey::new(state.revision, PresetMode::Manual, false);
    let initial: LiteSectionPayload =
        serde_json::from_value(super::factory(key.mode, &id)["lite"].clone()).expect("lite");
    let mut toggle = initial.clone();
    toggle.cfg.on = !toggle.cfg.on;
    let mut sizes = initial.clone();
    sizes.cfg.set_size_buttons(5);
    let mut sells = initial.clone();
    sells.cfg.set_sell_buttons(1);
    let capture = |state: &PresetState| rows(state.clone(), group, key.mode, [800., 600.], &[]);
    let mut picker = Picker {
        cached: Some((key, capture(&state))),
        ..Default::default()
    };
    for edited in [toggle, sizes, sells] {
        for (next, expected) in [(&edited, true), (&initial, false)] {
            state.remember(
                group,
                &id,
                Sections::from([("lite".into(), serde_json::json!(next))]),
            );
            assert!(picker.invalidate());
            assert!(picker.rows_for(key).is_none());
            picker.cached = Some((key, capture(&state)));
            let active = picker
                .rows_for(key)
                .expect("refilled")
                .iter()
                .find(|r| r.active)
                .expect("active");
            assert_eq!(active.edited, expected);
        }
    }
}

/// A collision must be named even when reselection fails. Only an order guard suggests editing.
#[test]
fn picker_regression_notices_use_actual_outcomes() {
    let _locale = crate::test_locale::force("en");
    let original = PresetName::Text("Example".into());
    let renamed = PresetName::Text("Example 2".into());
    assert!(restore_notice(&original, &original, false).is_none());
    for failed in [false, true] {
        let text = restore_notice(&original, &renamed, failed).expect("rename notice");
        assert!(text.contains("Example 2"));
        assert_eq!(text.contains("unchanged"), failed);
    }
    for (reason, clue) in [
        (PresetRefusal::ReadOnly, "read-only"),
        (PresetRefusal::MissingGroup, "group"),
        (PresetRefusal::ModeChanged, "mode"),
        (PresetRefusal::OrderEdit, "order"),
    ] {
        let (title, details) = Problem::Unavailable(reason).message();
        assert!(
            !title.is_empty() && details.contains(clue),
            "{title}: {details}"
        );
        assert!(!details.contains('\n'));
    }
}

/// Cached rows hold translated text, so a new language replaces them on the next render. A press
/// on a row drawn just before the switch still selects it.
#[test]
fn cached_rows_follow_the_language() {
    let mut picker = Picker::default();
    let mut previous: Option<RowKey> = None;
    for code in ["en", "ru", "zh"] {
        let _locale = crate::test_locale::force(code);
        let key = RowKey::new(7, PresetMode::Manual, false);
        assert!(
            picker.rows_for(key).is_none(),
            "{code}: rows of the previous language"
        );
        if let Some(old) = previous {
            let click = Action::Select(PresetId::builtin("scalping"));
            assert!(old.accepts(&click, PresetMode::Manual, 7));
        }
        let list = rows(
            PresetState::default(),
            "GROUP_A",
            key.mode,
            [800., 600.],
            &[],
        );
        picker.cached = Some((key, list));
        let shown = picker.rows_for(key).expect("same language");
        for row in shown.iter().filter(|row| row.id.0.starts_with("builtin.")) {
            let name = row.id.0.trim_start_matches("builtin.");
            let text = |part: &str| rust_i18n::t!(format!("presets.{part}.{name}")).to_string();
            assert_eq!(row.name, text("name"));
            assert_eq!(row.description, text("description"));
        }
        previous = Some(key);
    }
}
