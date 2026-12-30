//! Control placements in a real window, including rows outside the chart that owns the action.

use super::{FIRST, GROUP, SECOND, Stand, detached_root, with_cores};
use super::{Keys, Shell, Tab};
use crate::chrome::controls::{ControlHost, draw};
use crate::{Backend, chrome::controls::PopupAnchor};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    Styled as _, VisualTestContext, Window, div, point, px, size,
};
use moon_core::config::presets::sections::bars::{BarId, controls};
use moon_ui::MoonPalette;

mod contract;
mod empty_strip;
mod held;
mod interactions;
mod peer;
mod review;

/// Gathering a group's windows must remain possible when no pane owns the pointer.
#[test]
fn gather_needs_a_detached_window_but_no_active_chart() {
    with_cores(
        concat!(
            module_path!(),
            "::gather_needs_a_detached_window_but_no_active_chart"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend.clone());
            stand.register_group();
            stand.add_tab(7, &[FIRST, SECOND]);
            assert!(stand.active_chart().is_none());
            let detached = detached_root(app, backend.clone(), &[FIRST]);
            let visible = |s: &mut Stand, group: &str| {
                s.visual.update(|window, cx| {
                    let host = ControlHost {
                        window: window.window_handle(),
                        group,
                        row: &BarId::Header,
                        host: "header",
                        place: controls::GATHER,
                        count: None,
                        tab: None,
                    };
                    draw(
                        controls::GATHER,
                        host,
                        &backend,
                        None,
                        MoonPalette::active(cx),
                        cx,
                    )
                    .is_some()
                })
            };
            assert!(!visible(&mut stand, GROUP));
            backend.update(app, |b, _| {
                b.detached_chart_windows.push((GROUP.into(), detached));
            });
            assert!(visible(&mut stand, GROUP));
            assert!(!visible(&mut stand, "UNIT_02"));
            stand.close();
        },
    );
}

/// Install exactly these places, without changing the saved Lite choice.
fn install(stand: &mut Stand, keys: &[&str]) {
    use moon_core::config::presets::sections::bars;
    let mut groups = serde_json::to_value(bars::derive(&|_| false, 1, 0)).expect("base");
    let row = groups.get_mut("chart").unwrap().as_array_mut().unwrap();
    row.clear();
    for &place in keys {
        row.push(serde_json::json!({
            "kind": "control",
            "place": place,
            "key": place.split('~').next().unwrap(),
        }));
    }
    let saved = serde_json::from_value(groups).expect("valid chart list");
    stand.visual.update(|_, cx| {
        stand.backend.update(cx, |b, cx| {
            b.install_bars(GROUP, b.workspace_mode(GROUP).into(), Some(saved), cx);
        });
    });
    stand.draw();
}

/// Use ordinary controls for the prefix: timeframes yield to every other control first.
fn after_scales(stand: &mut Stand, count: usize, tail: &[&str]) {
    let places: Vec<_> = (0..count).map(|i| format!("chart.scale~{i:04}")).collect();
    let keys: Vec<_> = places
        .iter()
        .map(String::as_str)
        .chain(tail.iter().copied())
        .collect();
    install(stand, &keys);
}

/// A fixed-order loop, hidden duplicate or second Lite reader loses a measured slot.
fn placed_bounds(s: &mut Stand, keys: &[&'static str]) -> Vec<gpui::Bounds<gpui::Pixels>> {
    let mut right = gpui::px(0.);
    keys.iter()
        .map(|key| {
            let rect = s
                .visual
                .debug_bounds(key)
                .unwrap_or_else(|| panic!("missing {key}"));
            assert!(
                rect.left() >= right && rect.size.width > gpui::px(0.),
                "{key} overlaps: {rect:?}"
            );
            right = rect.right();
            rect
        })
        .collect()
}

const ROW: &[&str] = &[
    "chart.graphics",
    "header.clock",
    "chart.layout",
    "chart.graphics~abcd",
    "chart.timeframes",
];

/// A stored row is authoritative even when the previous default still shows candles.
#[test]
fn the_dock_paints_foreign_and_repeated_places_in_order() {
    with_cores(
        concat!(
            module_path!(),
            "::the_dock_paints_foreign_and_repeated_places_in_order"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend);
            stand.register_group();
            install(&mut stand, ROW);
            let faces = placed_bounds(&mut stand, ROW);
            assert!(stand.visual.debug_bounds("coin-field").is_none());
            assert_eq!(faces[0].size, faces[3].size);
            assert!(faces[4].size.width > faces[1].size.width);
            stand.close();
        },
    );
}

/// A detached chart must follow both order-only changes and a completely empty row.
#[test]
fn detached_header_repaints_the_same_places_including_reorders() {
    with_cores(
        concat!(
            module_path!(),
            "::detached_header_repaints_the_same_places_including_reorders"
        ),
        |app, backend| {
            let (mut stand, _) = Stand::detached(app, backend, &[FIRST]);
            install(&mut stand, ROW);
            placed_bounds(&mut stand, ROW);
            let reversed: Vec<_> = ROW.iter().copied().rev().collect();
            install(&mut stand, &reversed);
            placed_bounds(&mut stand, &reversed);
            install(&mut stand, &[]);
            for key in ROW {
                assert!(stand.visual.debug_bounds(key).is_none());
            }
            assert!(stand.visual.debug_bounds("coin-field").is_none());
            stand.close();
        },
    );
}

/// A real second row above the shell. Its children have no direct reference to the strip.
struct OtherRow {
    shell: Entity<Shell>,
    backend: Entity<Backend>,
    buttons: &'static [&'static str],
    painted: Vec<PopupAnchor>,
    widths: Vec<f32>,
    compact: bool,
    /// A detached Buttons row paints here while its shell remains in another window.
    target: Option<gpui::AnyWindowHandle>,
    /// Two real controllers can replace the whole dock without changing the owner of the row.
    pair: Option<[Entity<crate::chart_tabs::ChartTabs>; 2]>,
}

impl Render for OtherRow {
    /// Resolve the target again whenever the row repaints, keeping the previous frame clickable.
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.painted.clear();
        self.widths.clear();
        let mut row = moon_ui::h_flex()
            .pl(px(600.))
            .h(px(50.))
            .items_center()
            .gap(px(48.));
        for &place in self.buttons {
            let host = ControlHost {
                window: self.target.unwrap_or_else(|| w.window_handle()),
                group: GROUP,
                row: &BarId::Panel("Buttons".into()),
                host: "Buttons",
                place,
                count: None,
                tab: None,
            };
            let key = place.split('~').next().unwrap();
            if let Some(face) = draw(
                key,
                host,
                &self.backend,
                Some(&self.shell),
                MoonPalette::active(cx),
                cx,
            ) {
                self.painted.push(face.anchor.clone());
                self.widths.push(face.width);
                row = row.child(face.mount(self.compact).expect("face"));
            }
        }
        let content = match &self.pair {
            Some(pair) => moon_ui::h_flex()
                .size_full()
                .children(
                    pair.iter()
                        .cloned()
                        .map(|view| div().flex_1().min_w_0().h_full().child(view)),
                )
                .into_any_element(),
            None if self.target.is_some() => div().into_any_element(),
            None => self.shell.clone().into_any_element(),
        };
        moon_ui::v_flex()
            .size_full()
            .child(row)
            .child(div().flex_1().min_h_0().child(content))
    }
}

/// Keep chart and controls in the very same window, under independent GPUI entities.
fn other_row(
    app: &mut gpui::TestAppContext,
    backend: Entity<Backend>,
    buttons: &'static [&'static str],
) -> (Stand, Entity<OtherRow>) {
    let (state, mut built) = (backend.clone(), None);
    let window = app.open_window(size(px(1900.), px(1000.)), |w, cx| {
        let shell = cx.new(|cx| {
            Shell::new(
                state.clone(),
                GROUP.into(),
                None,
                0.,
                Default::default(),
                w,
                cx,
            )
        });
        let row = cx.new(|_| OtherRow {
            shell: shell.clone(),
            backend: state,
            buttons,
            painted: Vec::new(),
            widths: Vec::new(),
            compact: false,
            pair: None,
            target: None,
        });
        built = Some((shell, row.clone()));
        moon_ui::Root::new(row, w, cx)
    });
    let (shell, row) = built.expect("root");
    let mut stand = Stand {
        visual: VisualTestContext::from_window(window.into(), app),
        backend,
        keys: Keys::Group(shell),
    };
    stand.register_group();
    stand.draw();
    (stand, row)
}

/// The row keeps the exact bounds the owner painted, independent of text and scale.
fn anchors(s: &Stand, row: &Entity<OtherRow>) -> Vec<gpui::Bounds<gpui::Pixels>> {
    s.visual.read(|cx| {
        row.read(cx)
            .painted
            .iter()
            .map(|anchor| anchor.bounds.get().expect("painted"))
            .collect()
    })
}

/// A timeframe placed by itself changes this stack and its record, leaving Main untouched.
#[test]
fn another_row_controls_only_the_visible_stack() {
    with_cores(
        concat!(
            module_path!(),
            "::another_row_controls_only_the_visible_stack"
        ),
        |app, backend| {
            let (mut s, row) = other_row(app, backend, &[controls::TIMEFRAMES]);
            let stack = s.add_tab(7, &[FIRST]);
            let before = s.tabs(|tabs, cx| tabs.main.read(cx).candle_view().map(|cfg| cfg.tf_min));
            let places = anchors(&s, &row);
            assert_eq!(places.len(), 1, "no independent timeframe picker");
            let tf = places[0];
            s.visual
                .simulate_click(point(tf.right() - px(8.), tf.center().y), Modifiers::none());
            s.draw();
            s.tabs(|tabs, cx| {
                assert_eq!(stack.read(cx).candle_view().unwrap().tf_min, 1440);
                assert_eq!(
                    tabs.main.read(cx).candle_view().map(|cfg| cfg.tf_min),
                    before
                );
                let specs = &tabs.backend.read(cx).chart_specs;
                let saved = specs
                    .iter()
                    .find(|t| t.num == 7 && t.group == GROUP)
                    .expect("tab");
                assert_eq!(saved.candle_view.unwrap().tf_min, 1440);
            });
            let tiles = s.add_tab(8, &[FIRST, SECOND]);
            assert!(s.active_chart().is_none(), "neither pane is pointed at");
            let tiled = anchors(&s, &row);
            assert_eq!(tiled, places, "the stack keeps its settings without a pane");
            let tf = tiled[0];
            s.visual
                .simulate_click(point(tf.left() + px(8.), tf.center().y), Modifiers::none());
            s.draw();
            assert_eq!(
                tiles.read_with(app, |stack, _| stack.candle_view().unwrap().tf_min),
                1
            );
            assert_eq!(
                stack.read_with(app, |stack, _| stack.candle_view().unwrap().tf_min),
                1440
            );
            s.close();
        },
    );
}

/// A button from another row cannot open on its twin or leave a stale editor on the next tab.
#[test]
fn repeated_popups_belong_to_the_pressed_placement() {
    with_cores(
        concat!(
            module_path!(),
            "::repeated_popups_belong_to_the_pressed_placement"
        ),
        |app, backend| {
            let (mut s, row) = other_row(app, backend, &["chart.layout", "chart.layout~abcd"]);
            s.add_tab(7, &[FIRST]);
            let places = anchors(&s, &row);
            assert_eq!(places.len(), 2, "both copies must be actionable");
            for i in [1, 0] {
                s.visual
                    .simulate_click(places[i].center(), Modifiers::none());
                s.draw();
                let popup = s
                    .visual
                    .debug_bounds("chart-layout-popover:popup")
                    .expect("layout editor");
                assert!(
                    (popup.right() - places[i].right()).abs() < px(3.),
                    "placement {i}, {popup:?}"
                );
            }
            row.update(app, |probe, cx| {
                probe.buttons = &["chart.layout~abcd"];
                cx.notify();
            });
            s.draw();
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_none()
            );
            let only = anchors(&s, &row)[0].center();
            s.visual.simulate_click(only, Modifiers::none());
            s.draw();
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_some()
            );
            s.visual.update(|window, cx| {
                let view = s.backend.read(cx).preset_charts[GROUP].upgrade().unwrap();
                view.update(cx, |host, cx| {
                    moon_ui::Panel::set_active(host, false, window, cx);
                    assert!(
                        host.popup.current().is_none(),
                        "a covered chart retained its borrowed editor"
                    );
                    moon_ui::Panel::set_active(host, true, window, cx);
                });
            });
            s.draw();
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_none()
            );
            s.visual.simulate_click(only, Modifiers::none());
            s.draw();
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_some()
            );
            s.show(Tab::Main);
            assert!(
                s.visual
                    .debug_bounds("chart-layout-popover:popup")
                    .is_none()
            );
            s.close();
        },
    );
}

/// An open menu cannot retarget its delayed pick to another tab, even between two frames.
#[test]
fn scale_menu_refuses_a_tab_switched_after_paint() {
    with_cores(
        concat!(
            module_path!(),
            "::scale_menu_refuses_a_tab_switched_after_paint"
        ),
        |app, backend| {
            let (mut s, row) = other_row(app, backend, &["chart.scale"]);
            let previous = s.add_tab(6, &[SECOND]);
            let current = s.add_tab(7, &[FIRST]);
            let button = anchors(&s, &row);
            assert_eq!(button.len(), 1, "the menu needs a chart");
            s.visual
                .simulate_click(button[0].center(), Modifiers::none());
            s.draw();
            let choice = s
                .visual
                .debug_bounds("tabs-scale-dropdown:menu:item:2")
                .expect("20%")
                .center();
            s.visual.simulate_click(choice, Modifiers::none());
            s.draw();
            assert_eq!(current.read_with(app, |stack, _| stack.scale()), Some(0.20));
            let before = previous.read_with(app, |stack, _| stack.scale());
            s.visual
                .simulate_click(button[0].center(), Modifiers::none());
            s.draw();
            let choice = s
                .visual
                .debug_bounds("tabs-scale-dropdown:menu:item:1")
                .expect("50%")
                .center();
            // A keyboard selection can change tabs while the menu item is pressed.
            s.visual
                .simulate_mouse_down(choice, gpui::MouseButton::Left, Modifiers::none());
            s.visual.update(|_, cx| {
                let view = s.backend.read(cx).preset_charts[GROUP].upgrade().unwrap();
                view.update(cx, |tabs, _| {
                    tabs.active = Tab::Add(6, moon_core::config::ChartBucket::Shared)
                });
            });
            s.visual
                .simulate_mouse_up(choice, gpui::MouseButton::Left, Modifiers::none());
            s.draw();
            assert_eq!(
                previous.read_with(app, |stack, _| stack.scale()),
                before,
                "stale pick reached another tab"
            );
            assert_eq!(current.read_with(app, |stack, _| stack.scale()), Some(0.20));
            assert!(
                s.visual
                    .debug_bounds("tabs-scale-dropdown:menu:item:1")
                    .is_none()
            );
            s.close();
        },
    );
}

/// A moved field anchors to the pressed copy and gives back the keyboard when its row goes away.
#[test]
fn a_moved_coin_field_drops_its_list_and_focus_on_removal() {
    use crate::chart_tabs::common::CoinPopupHost as _;
    use gpui::Focusable as _;
    with_cores(
        concat!(
            module_path!(),
            "::a_moved_coin_field_drops_its_list_and_focus_on_removal"
        ),
        |app, backend| {
            let (mut s, row) = other_row(
                app,
                backend,
                &["chart.coin_search", "chart.coin_search~abcd"],
            );
            s.add_tab(4, &[FIRST]);
            install(&mut s, &[]);
            let fields = anchors(&s, &row);
            assert_eq!(fields.len(), 2, "independent market fields");
            s.visual
                .simulate_click(fields[1].center(), Modifiers::none());
            s.draw();
            let focus = s.tabs(|tabs, cx| tabs.coin_field().read(cx).focus_handle(cx));
            let list = s.visual.debug_bounds("chart-coin-list").expect("matches");
            assert!(
                (list.right() - fields[1].right()).abs() < px(3.),
                "{list:?}, {fields:?}"
            );
            assert!(list.top() >= fields[1].bottom());
            assert!(s.visual.update(|w, _| focus.is_focused(w)));
            row.update(app, |probe, cx| {
                probe.buttons = &["chart.coin_search"];
                cx.notify();
            });
            s.draw();
            assert!(s.visual.debug_bounds("chart-coin-list").is_none());
            assert!(!s.visual.update(|w, _| focus.is_focused(w)));
            s.close();
        },
    );
}

/// Each priority group must keep a prefix. A folded timeframe remains independently clickable.
#[test]
fn narrow_rows_keep_a_complete_prefix_and_open_the_tail() {
    use crate::window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W};
    use moon_core::config::UiThemeMode;
    const ORDER: &[&str] = &[
        "chart.graphics",
        "chart.timeframes",
        "chart.fig_tools",
        "chart.timeframes~aaaa",
        "chart.layout",
        "chart.timeframes~bbbb",
        "chart.labels",
        "chart.timeframes~cccc",
        "chart.scale",
        "chart.timeframes~dddd",
        "chart.volumes",
    ];
    with_cores(
        concat!(
            module_path!(),
            "::narrow_rows_keep_a_complete_prefix_and_open_the_tail"
        ),
        |app, backend| {
            let (mut s, stack) = Stand::detached(app, backend, &[FIRST]);
            install(&mut s, ORDER);
            s.visual
                .simulate_resize(size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H)));
            for zoom in [1., 2.] {
                s.visual.update(|w, cx| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(
                            UiThemeMode::Light,
                            zoom,
                        ),
                        cx,
                    );
                    w.set_content_zoom(zoom, cx);
                });
                for language in moon_core::config::Language::ALL {
                    let locale = language.code();
                    rust_i18n::set_locale(locale);
                    s.draw();
                    let mut last = px(0.);
                    let mut hidden = [false; 2];
                    for &key in ORDER {
                        let group = usize::from(key.starts_with(controls::TIMEFRAMES));
                        if let Some(b) = s.visual.debug_bounds(key) {
                            assert!(
                                !hidden[group] && b.left() >= last && b.right() > b.left(),
                                "{locale} {zoom} {key} {b:?} after {last:?}"
                            );
                            last = b.right();
                        } else {
                            hidden[group] = true;
                        }
                    }
                    let more = s.visual.debug_bounds("chart-more").expect("overflow");
                    assert!(last > px(0.) && hidden[1] && more.left() >= last);
                    if hidden[0] {
                        assert!(
                            s.visual.debug_bounds(controls::TIMEFRAMES).is_none(),
                            "{locale} {zoom}: a timeframe displaced another control"
                        );
                    }
                    assert!(more.right() <= s.visual.update(|w, _| w.viewport_size().width));
                }
            }
            let more = s.visual.debug_bounds("chart-more").unwrap();
            let zoom = s.visual.update(|w, _| w.content_zoom());
            s.visual
                .simulate_click(more.center().map(|p| p * zoom), Modifiers::none());
            s.draw();
            let tail = s
                .visual
                .debug_bounds("placed-controls")
                .expect("folded controls");
            assert!(
                tail.left() >= px(0.)
                    && tail.right() <= s.visual.update(|w, _| w.viewport_size().width)
            );
            let hidden = ORDER
                .iter()
                .filter(|&&key| s.visual.debug_bounds(key).is_none())
                .position(|key| key.starts_with(controls::TIMEFRAMES))
                .unwrap();
            let tf = s
                .visual
                .debug_bounds(["overflow-slot-0", "overflow-slot-1", "overflow-slot-2"][hidden])
                .expect("first hidden timeframe");
            s.visual.simulate_click(
                point(tf.right() - px(8.), tf.center().y).map(|p| p * zoom),
                Modifiers::none(),
            );
            s.draw();
            assert_eq!(
                stack.read_with(app, |stack, _| stack.candle_view().unwrap().tf_min),
                1440
            );
            s.close();
        },
    );
}

/// Each chart control must provide a real face to a button panel. Unavailable group-only buttons
/// are omitted here and covered separately.
#[test]
fn another_row_receives_every_available_chart_face() {
    const BUTTONS: &[&str] = &[
        "chart.coin_search",
        "chart.timeframes",
        "chart.fig_tools",
        "chart.scale",
        "chart.candles",
        "chart.graphics",
        "chart.history",
        "chart.labels",
        "chart.auto_figures",
        "chart.volumes",
        "chart.layout",
    ];
    with_cores(
        concat!(
            module_path!(),
            "::another_row_receives_every_available_chart_face"
        ),
        |app, backend| {
            let (mut s, row) = other_row(app, backend, BUTTONS);
            s.visual.simulate_resize(size(px(3200.), px(900.)));
            s.add_tab(4, &[FIRST]);
            let buttons = anchors(&s, &row);
            assert_eq!(buttons.len(), BUTTONS.len());
            let widths = row.read_with(app, |probe, _| probe.widths.clone());
            for ((key, rect), expected) in BUTTONS.iter().zip(&buttons).zip(widths) {
                assert!(
                    rect.size.width > px(0.) && rect.size.height > px(0.),
                    "{key} has no face"
                );
                assert!(
                    (rect.size.width - px(expected)).abs() <= px(1.),
                    "{key} painted {rect:?}, announced {expected}"
                );
            }
            for pair in buttons.windows(2) {
                assert!(pair[0].right() <= pair[1].left());
            }
            s.close();
        },
    );
}

/// The preset tab and the saved set must both remember the change with the strip switched off.
#[test]
fn a_borrowed_control_updates_the_preset_and_saved_set_together() {
    use moon_core::config::presets::sections::{
        blocks::{BlockSettings, ChartBlock, ChartTab, CoinRef, CoreRef},
        chart_tabs::TabKind,
    };
    with_cores(
        concat!(
            module_path!(),
            "::a_borrowed_control_updates_the_preset_and_saved_set_together"
        ),
        |app, backend| {
            backend.update(app, |b, _| {
                b.presets.group_mut(GROUP);
                b.presets_writable = true;
            });
            let (mut s, row) = other_row(app, backend.clone(), &[controls::TIMEFRAMES]);
            let (num, bucket, _) =
                s.tabs(|tabs, cx| tabs.ordinary_tab(vec![super::key(FIRST)], cx).unwrap());
            backend.update(app, |b, cx| {
                b.edit_block(
                    GROUP,
                    "ChartTabs",
                    |entry| {
                        entry.settings = Some(BlockSettings::Chart(ChartBlock {
                            tabs: vec![ChartTab {
                                id: "local".into(),
                                kind: TabKind::Custom,
                                set: Some(num),
                                coin: CoinRef::Stack,
                                core: CoreRef::All,
                                view: None,
                                main_detects: None,
                            }],
                            strip: Some(false),
                            shown: Some("local".into()),
                        }));
                    },
                    cx,
                );
            });
            s.show(Tab::Custom(num, bucket));
            let positions = anchors(&s, &row);
            assert_eq!(
                positions.len(),
                1,
                "a single visible pane is a target even without a native strip"
            );
            let tf = positions[0];
            s.visual
                .simulate_click(point(tf.right() - px(8.), tf.center().y), Modifiers::none());
            s.draw();
            s.tabs(|tabs, cx| {
                let b = tabs.backend.read(cx);
                let block = crate::chart_tabs::blocks::chart(b, GROUP, "ChartTabs").unwrap();
                assert_eq!(
                    block.tabs[0].view.as_ref().unwrap().candle_view.tf_min,
                    1440
                );
                let saved = b
                    .chart_specs
                    .iter()
                    .find(|t| t.num == num && t.group == GROUP && t.tab == "local")
                    .expect("saved set");
                assert_eq!(saved.candle_view.unwrap().tf_min, 1440);
                assert_eq!(
                    tabs.active_stack()
                        .unwrap()
                        .read(cx)
                        .candle_view()
                        .unwrap()
                        .tf_min,
                    1440
                );
            });
            // ordinary_tab holds the new stack until the five-second order-book gate expires.
            s.visual
                .executor()
                .advance_clock(std::time::Duration::from_secs(6));
            s.visual.run_until_parked();
            s.close();
        },
    );
}

/// A folded copy no longer owns its original popover, including after the row grows again.
#[test]
fn folding_a_layout_editor_retires_focus_and_does_not_reopen() {
    use crate::chart_tabs::{common::LayoutPopupHost as _, popup_slot::ChartPopup};
    use gpui::Focusable as _;
    with_cores(
        concat!(
            module_path!(),
            "::folding_a_layout_editor_retires_focus_and_does_not_reopen"
        ),
        |app, backend| {
            let (mut s, _) = Stand::detached(app, backend, &[FIRST]);
            s.visual.simulate_resize(size(px(2400.), px(900.)));
            after_scales(
                &mut s,
                9,
                &[
                    "chart.graphics",
                    "chart.timeframes",
                    "chart.fig_tools",
                    "chart.timeframes~aaaa",
                    "chart.layout",
                ],
            );
            let gear = s.visual.debug_bounds("chart.layout").expect("visible gear");
            s.visual.simulate_click(gear.center(), Modifiers::none());
            s.draw();
            let Keys::Detached(view) = &s.keys else {
                unreachable!()
            };
            let view = view.clone();
            let field = s.visual.update(|w, cx| {
                let host = view.read(cx);
                assert!(host.popup_shows(ChartPopup::Layout));
                let handle = host.fit_input().read(cx).focus_handle(cx);
                w.focus(&handle, cx);
                handle
            });
            assert!(s.visual.update(|w, _| field.is_focused(w)));
            for width in [520., 2400.] {
                s.visual.simulate_resize(size(px(width), px(780.)));
                s.draw();
                assert_eq!(
                    s.visual.debug_bounds("chart.layout").is_some(),
                    width == 2400.
                );
                assert!(!view.read_with(app, |host, _| host.popup_shows(ChartPopup::Layout)));
                assert!(!s.visual.update(|w, _| field.is_focused(w)));
                assert!(
                    s.visual
                        .debug_bounds("detached-chart-layout-popover:popup")
                        .is_none()
                );
            }
            s.close();
        },
    );
}
