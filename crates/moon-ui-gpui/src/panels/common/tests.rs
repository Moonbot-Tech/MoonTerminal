//! Shared panel layout probes and regression coverage for repaint pacing.

use super::{GateStep, RenderGate};
use std::time::{Duration, Instant};

thread_local! {
    /// Record the view's own render context after the hover delay, not the trigger's.
    pub(super) static TOOLTIP_LOOK: std::cell::Cell<Option<(moon_ui::MoonPalette, f32)>> =
        const { std::cell::Cell::new(None) };
}

/// Discard any earlier hover before arming another trigger in the same window.
pub(crate) fn take_tooltip_look() -> Option<(moon_ui::MoonPalette, f32)> {
    TOOLTIP_LOOK.take()
}

/// Lay out the default dock columns with a synthetic row at the requested width.
///
/// Use full-width element cells like the production Core and Coin cells. The content box
/// of a text cell would only measure its glyphs.
pub(in crate::panels) fn dock_table(
    columns: Vec<moon_ui::MoonDataTableColumn>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, px};
    let count = columns.len();
    gpui::div()
        .debug_selector(|| "dock-table".into())
        .w_full()
        .h(px(150.0))
        .child(
            moon_ui::MoonDataTable::new("dock-table-probe", 1, move |_, _, _| {
                moon_ui::MoonDataRow::new(
                    (0..count)
                        .map(|_| moon_ui::MoonDataCell::element(gpui::div().size_full()))
                        .collect::<Vec<_>>(),
                )
            })
            .columns(columns)
            .style(crate::design::table_style(moon_ui::MoonPalette::active(cx))),
        )
        .into_any_element()
}

/// Admit a subsequent sample without sleeping or weakening the production floor.
pub(in crate::panels) fn elapse_floor(gate: &mut RenderGate) {
    gate.last_notify_at = Some(Instant::now() - Duration::from_millis(251));
}

/// A clock-only tick must not request row collection.
#[test]
fn second_rollover_repaints_without_rebuild() {
    let mut gate = RenderGate::default();
    assert_eq!(gate.step(7, 1000.0), GateStep::Rebuild);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(7, 2000.0), GateStep::Repaint);
}

/// Data changes must still rebuild even within the same wall-clock second.
#[test]
fn sig_move_rebuilds() {
    let mut gate = RenderGate::default();
    gate.step(7, 1000.0);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 1100.0), GateStep::Rebuild);
}

/// Rejected samples must remain eligible after the shared floor expires.
#[test]
fn floor_suppresses_both() {
    let mut gate = RenderGate::default();
    gate.step(7, 1000.0);
    assert_eq!(gate.step(7, 2000.0), GateStep::Idle);
    assert_eq!(gate.step(8, 2000.0), GateStep::Idle);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 2000.0), GateStep::Rebuild);
    assert_eq!(gate.step(8, 3000.0), GateStep::Idle);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 3000.0), GateStep::Repaint);
}

/// Hidden samples coalesce and cannot cause a second activation catch-up.
#[test]
fn inactive_gate_defers_then_catches_up_once() {
    let mut gate = RenderGate::default();
    assert!(!gate.set_active(false));
    assert_eq!(gate.step(7, 1000.0), GateStep::Idle);
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 2000.0), GateStep::Idle);
    assert!(gate.set_active(true));
    assert!(!gate.set_active(true));
    elapse_floor(&mut gate);
    assert_eq!(gate.step(8, 2000.0), GateStep::Idle);
    gate.set_active(false);
    assert!(!gate.set_active(true));
}

/// Detached panels lacking activation events must keep receiving updates.
#[test]
fn default_gate_is_active() {
    let mut gate = RenderGate::default();
    assert_eq!(gate.step(1, 1000.0), GateStep::Rebuild);
}

/// Merely switching an unchanged tab must not collect rows.
#[test]
fn activation_without_pending_is_noop() {
    let mut gate = RenderGate::default();
    assert!(!gate.set_active(true));
    assert!(!gate.set_active(false));
    assert!(!gate.set_active(true));
}

/// The Orders compatibility wrapper must keep the same admission decisions.
#[test]
fn should_notify_matches_step() {
    let mut step = RenderGate::default();
    let mut notify = RenderGate::default();
    for (sig, ms) in [(1, 1000.0), (1, 1000.0), (1, 2000.0), (2, 2100.0)] {
        elapse_floor(&mut step);
        elapse_floor(&mut notify);
        assert_eq!(
            notify.should_notify(sig, ms),
            step.step(sig, ms) != GateStep::Idle
        );
    }
    step.set_active(false);
    notify.set_active(false);
    elapse_floor(&mut step);
    elapse_floor(&mut notify);
    assert_eq!(
        notify.should_notify(3, 3000.0),
        step.step(3, 3000.0) != GateStep::Idle
    );
}

/// Reverting the sound picker to a fixed 94-wide box must fail: every built-in sound, every
/// language, both font steps, shows whole on the shared sound trigger.
#[gpui::test]
fn sound_names_show_whole_on_the_sound_trigger(cx: &mut gpui::TestAppContext) {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _};

    let names = crate::media::sound::builtin_names();
    crate::controls::trigger_fit::probe::every_locale(
        cx,
        move |_, cx| {
            let mut col = gpui::div().flex().flex_col();
            for (ix, name) in names.iter().enumerate() {
                col = col.child(
                    gpui::div()
                        .flex_none()
                        .debug_selector(move || format!("snd-{ix}"))
                        .child(super::sound_dropdown(
                            format!("probe-snd-{ix}"),
                            name.to_string(),
                            super::SOUND_TRIGGER_MIN_W,
                            cx,
                        )),
                );
            }
            col.into_any_element()
        },
        |frame| {
            for (ix, name) in names.iter().enumerate() {
                frame.assert_holds(&format!("snd-{ix}"), name);
            }
        },
    );
}

/// What `MoonDataTable` keeps free on the left and on the right of a cell's content, in pixels.
const CELL_PAD: [f32; 2] = [12.0, 8.0];

/// Left and right edges of the cells as they were last drawn. The window's `debug_bounds` cannot tell
/// them here: a frame that reuses a cached view records none.
type DrawnCells = std::rc::Rc<std::cell::RefCell<Vec<[f32; 2]>>>;

/// A dock tab with one table: a cached view, as the dock draws it, that nothing else repaints.
struct FirstStartTab {
    drawn: DrawnCells,
    columns: Vec<moon_ui::MoonDataTableColumn>,
    state: gpui::Entity<moon_ui::MoonDataTableState>,
}

impl gpui::Render for FirstStartTab {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        let p = moon_ui::MoonPalette::active(cx);
        let count = self.columns.len();
        let drawn = self.drawn.clone();
        let table = moon_ui::MoonDataTable::new("first-start-table", 1, move |_, _, _| {
            moon_ui::MoonDataRow::new(
                (0..count)
                    .map(|ix| {
                        let drawn = drawn.clone();
                        let probe = gpui::canvas(
                            move |bounds, _, _| {
                                drawn.borrow_mut()[ix] = [
                                    f32::from(bounds.left()) - CELL_PAD[0],
                                    f32::from(bounds.right()) + CELL_PAD[1],
                                ];
                            },
                            |_, _, _, _| {},
                        );
                        moon_ui::MoonDataCell::element(probe.w_full().h(gpui::px(8.0)))
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .columns(self.columns.clone())
        .state(&self.state)
        .style(crate::design::table_style(p));
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .child(super::data_table_host(
                "first-start-host",
                false,
                "",
                p,
                cx,
                table,
            ))
    }
}

/// The dock around [`FirstStartTab`]: it gives the tab its width.
struct FirstStartDock {
    width: f32,
    tab: gpui::Entity<FirstStartTab>,
}

impl gpui::Render for FirstStartDock {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .w(gpui::px(self.width))
            .h(gpui::px(150.0))
            .child(
                gpui::AnyView::from(self.tab.clone())
                    .cached(gpui::StyleRefinement::default().size_full()),
            )
    }
}

/// Lay a table out as the first start does: at `widths[0]`, then at each next width, with no other
/// repaint. The columns must reach the right edge without changing the saved widths.
///
/// Args:
///     columns: The table's own column definitions, in source order.
///     set: Widths set by hand, by column key. Empty for a new profile. When given, every column has
///         one, none is a filler and the tab leaves every scaled width above its Fit floor.
///     widths: Widths of the tab, first frames first.
pub(in crate::panels) fn assert_first_start(
    cx: &mut gpui::TestAppContext,
    columns: Vec<moon_ui::MoonDataTableColumn>,
    set: &std::collections::HashMap<String, f32>,
    widths: &[f32],
) {
    use gpui::AppContext as _;
    cx.update(moon_ui::init);
    let keys: Vec<String> = columns.iter().map(|c| c.key.to_string()).collect();
    let total: f32 = set.values().sum();
    let drawn = DrawnCells::new(vec![[0.0; 2]; keys.len()].into());
    let state = cx.new(|_| {
        let mut state = moon_ui::MoonDataTableState::new();
        state.column_widths = set.clone();
        state
    });
    let tab = cx.new(|_| FirstStartTab {
        drawn: drawn.clone(),
        columns,
        state: state.clone(),
    });
    let window = cx.open_window(gpui::size(gpui::px(2_600.0), gpui::px(200.0)), |_, _| {
        FirstStartDock {
            width: widths[0],
            tab,
        }
    });
    let dock = window.root(cx).expect("dock");
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for &width in widths {
        dock.update(&mut visual, |dock, cx| {
            dock.width = width;
            cx.notify();
        });
        visual.run_until_parked();
        let drawn = drawn.borrow();
        let right = drawn.last().expect("column")[1];
        assert!(
            (right - width).abs() <= 1.0,
            "the columns end at {right} in a tab {width} wide"
        );
        if !set.is_empty() {
            // Fit also scales down on overflow. Either edge can round by half a pixel.
            for (key, cell) in keys.iter().zip(drawn.iter()) {
                let shown = cell[1] - cell[0];
                let expected = width * set[key] / total;
                assert!(
                    (shown - expected).abs() <= 1.0,
                    "{key} is {shown} wide, expected {expected} in a tab {width} wide"
                );
            }
        }
        assert_eq!(
            &state.read_with(&visual, |s, _| s.column_widths.clone()),
            set
        );
    }
}

/// A real backend and window with no panel root, so a frame cannot consume pending requests.
pub(in crate::panels) struct PanelTest {
    pub backend: gpui::Entity<crate::Backend>,
    window: gpui::WindowHandle<moon_ui::Root>,
    host: gpui::Entity<FooterDock>,
    pub app: gpui::TestAppContext,
}

/// Exercise observers between edits on an isolated synthetic group.
pub(in crate::panels) fn with_panel(test: &str, check: fn(&mut PanelTest)) {
    use crate::test_support::fixtures;
    use gpui::AppContext as _;
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            crate::test_locale::warm();
            let mut app = fixtures::visual_app();
            app.update(moon_ui::init);
            let backend = app.update(|cx| fixtures::backend_with_cores(3, cx));
            backend.update(&mut app, |b, _| {
                b.presets_writable = true;
                b.opening_group_windows.insert("UNIT_01".into());
                b.layout
                    .workspace_mode_by_group
                    .insert("UNIT_01".into(), moon_core::config::WorkspaceMode::Classic);
            });
            let host = app.new(|_| FooterDock::default());
            let window = app.open_window(gpui::size(gpui::px(920.), gpui::px(480.)), |w, cx| {
                moon_ui::Root::new(host.clone(), w, cx)
            });
            let mut test = PanelTest {
                backend,
                window,
                host,
                app,
            };
            check(&mut test);
        })
    });
}

impl PanelTest {
    /// Keep a full dock visible while an existing tab receives new settings.
    pub(in crate::panels) fn mount(&mut self, dock: gpui::Entity<moon_ui::DockArea>) {
        self.host.update(&mut self.app, |host, cx| {
            host.width = 800.;
            host.panel = Some(dock.into());
            cx.notify();
        });
        let mut visual = gpui::VisualTestContext::from_window(self.window.into(), &self.app);
        visual.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    /// Each step returns to GPUI before the next assertion.
    pub(in crate::panels) fn step<R>(
        &mut self,
        f: impl FnOnce(&gpui::Entity<crate::Backend>, &mut gpui::Window, &mut gpui::App) -> R,
    ) -> R {
        self.window
            .update(&mut self.app, |_, w, cx| f(&self.backend, w, cx))
            .expect("test window")
    }

    /// Replace the live entry as a preset application would.
    pub(in crate::panels) fn publish(&mut self, name: &str, value: serde_json::Value) {
        self.backend.update(&mut self.app, |b, cx| {
            b.edit_block(
                "UNIT_01",
                name,
                |entry| *entry = serde_json::from_value(value).expect("entry"),
                cx,
            );
        });
    }

    /// Switch rail authority without replacing any retained view.
    pub(in crate::panels) fn rail(&mut self, id: u64) {
        self.backend.update(&mut self.app, |b, cx| {
            b.layout.workspace_mode_by_group.insert(
                "UNIT_01".into(),
                moon_core::config::WorkspaceMode::AutoTrading,
            );
            b.layout
                .auto_workspace_core_by_group
                .insert("UNIT_01".into(), id);
            cx.notify();
        });
    }

    /// A real MoonUI drag must update only this copy, even when it started with no settings.
    pub(in crate::panels) fn drag(
        &mut self,
        name: &str,
        state: gpui::Entity<moon_ui::MoonDataTableState>,
        keys: &[&'static str],
    ) {
        let before = self
            .backend
            .read_with(&self.app, |b, _| b.layout.table_column_order.clone());
        state.update(&mut self.app, |s, cx| {
            assert!(s.move_column_before(
                &keys[1].into(),
                &keys[0].into(),
                keys.iter().copied().map(Into::into)
            ));
            cx.notify();
        });
        self.backend.read_with(&self.app, |b, _| {
            assert_eq!(b.layout.table_column_order, before);
            let block = b.block("UNIT_01", name).expect("copy owns the drag");
            let value = serde_json::json!(block);
            let order = value
                .pointer("/settings/columns/order")
                .and_then(|v| v.as_array())
                .expect("saved order");
            assert_eq!(order[0], keys[1]);
            assert_eq!(order[1], keys[0]);
            assert!(
                b.block("UNIT_01", name.split_once('~').expect("copy").0)
                    .is_none()
            );
        });
    }
}

/// A second dock tab sharing the group's stores until the first edit.
pub(in crate::panels) fn instance(name: &str) -> crate::panels::instance::BlockCx {
    crate::panels::instance::BlockCx {
        preview: None,
        group: "UNIT_01".into(),
        name: name.into(),
    }
}

/// The same clipped slot a dock gives the panel. Its width is in content pixels.
#[derive(Default)]
struct FooterDock {
    panel: Option<gpui::AnyView>,
    width: f32,
    height: Option<f32>,
}

impl gpui::Render for FooterDock {
    /// Mount the production panel under a measurable viewport.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        gpui::div()
            .debug_selector(|| "footer-slot".into())
            .w(gpui::px(self.width))
            .h(gpui::px(self.height.unwrap_or(425.)))
            .overflow_hidden()
            .children(self.panel.clone())
    }
}

type FigureBounds = gpui::Bounds<gpui::Pixels>;

thread_local! {
    static FIGURES: std::cell::RefCell<Option<Vec<(FigureBounds, FigureBounds, bool)>>> = const { std::cell::RefCell::new(None) };
}

/// Include suppressed figures so a broken clip cannot hide the evidence.
pub(super) fn record_figure(bounds: FigureBounds, clip: FigureBounds, painted: bool) {
    FIGURES.with_borrow_mut(|probe| {
        if let Some(figures) = probe {
            figures.push((bounds, clip, painted));
        }
    });
}

impl PanelTest {
    /// Resize the slot without replacing the panel or its scroll handles.
    pub(in crate::panels) fn set_height(&mut self, height: f32) {
        self.host.update(&mut self.app, |host, cx| {
            host.height = Some(height);
            cx.notify();
        });
    }

    /// Cover all eight languages at the common zoom and both ends of the preset slider.
    pub(in crate::panels) fn check_figures<P: gpui::Render>(
        &mut self,
        panel: gpui::Entity<P>,
        count: Option<&'static str>,
        wide_figures: usize,
    ) {
        use gpui::px;
        let mut visual = gpui::VisualTestContext::from_window(self.window.into(), &self.app);
        self.host
            .update(&mut visual, |host, _| host.panel = Some(panel.into()));
        for code in ["ru", "en", "es", "uk", "tr", "pt", "vi", "zh"] {
            let _locale = crate::test_locale::force(code);
            for scale in [0.5, 1., 2.] {
                // At 200% the widest 600px slot must still fit inside its parent window.
                let factor = f32::max(scale, 1.);
                visual.simulate_resize(gpui::size(px(920. * factor), px(480. * factor)));
                visual.update(|w, cx| w.set_content_zoom(scale, cx));
                for width in [220., 260., 320., 400., 480., 540., 600.] {
                    self.host.update(&mut visual, |host, cx| {
                        host.width = width;
                        cx.notify();
                    });
                    FIGURES.set(Some(Vec::new()));
                    visual.update(|w, cx| {
                        w.refresh();
                        let _ = w.draw(cx);
                    });
                    let slot = visual.debug_bounds("footer-slot").expect("real panel slot");
                    assert_eq!(slot.size.width, px(width));
                    if width == 600.
                        && let Some(selector) = count
                    {
                        assert!(
                            visual.debug_bounds(selector).is_some(),
                            "{selector} replaced by a connection warning"
                        );
                    }
                    let figures = FIGURES.take().expect("frame");
                    assert!(
                        !figures.is_empty(),
                        "missing footer at {code} {width} {scale}"
                    );
                    if width == 600. {
                        assert_eq!(figures.len(), wide_figures, "{code} {scale} {figures:?}");
                        assert!(figures.iter().any(|(_, _, painted)| *painted));
                    }
                    for (bounds, clip, painted) in figures {
                        let left = slot.left().max(clip.left());
                        let right = slot.right().min(clip.right());
                        assert_eq!(
                            painted,
                            left <= bounds.left() && bounds.right() <= right,
                            "{code} {width} {scale}: {bounds:?} in {slot:?} with {clip:?}"
                        );
                    }
                }
            }
        }
    }
}

impl PanelTest {
    /// Apply shared dock visibility through the same event a preset sends to retained panels.
    pub(in crate::panels) fn publish_visibility(&mut self) {
        self.backend.update(&mut self.app, |b, cx| {
            for (id, key) in [
                ("orders-table:dock", "side"),
                ("report-table-v2:dock", "buydate"),
            ] {
                b.layout
                    .table_visible_columns
                    .insert(id.into(), vec![key.into()]);
            }
            cx.emit(crate::persistence::table_persist::PresetColumns {
                group: "UNIT_01".into(),
                orders: Vec::new(),
                report: false,
                orders_visibility: true,
                report_visibility: true,
            });
        });
    }
}

/// Render a real selector in isolation so background queries cannot change its menu mid-click.
struct MenuHost<F>(F);

impl<F: Fn(&mut gpui::App) -> gpui::AnyElement + 'static> gpui::Render for MenuHost<F> {
    /// Size the hit target to the trigger, independently of its localized width.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        moon_ui::h_flex().child(
            gpui::div()
                .flex_none()
                .debug_selector(|| "selector-trigger".into())
                .child((self.0)(cx)),
        )
    }
}

impl PanelTest {
    /// Draw a retained panel in the same slot used for footer checks.
    pub(in crate::panels) fn draw_panel(
        &mut self,
        panel: impl Into<gpui::AnyView>,
    ) -> gpui::VisualTestContext {
        self.host.update(&mut self.app, |host, cx| {
            host.width = 800.;
            host.panel = Some(panel.into());
            cx.notify();
        });
        let mut visual = gpui::VisualTestContext::from_window(self.window.into(), &self.app);
        visual.update(|w, cx| {
            w.refresh();
            let _ = w.draw(cx);
        });
        visual
    }

    /// Drive both clicks through MoonUI, including the production menu item's callback.
    pub(in crate::panels) fn choose(
        &mut self,
        menu: impl Fn(&mut gpui::App) -> gpui::AnyElement + 'static,
        item: &'static str,
    ) {
        use gpui::AppContext as _;
        let host = self.app.new(|_| MenuHost(menu));
        let mut visual = self.draw_panel(host);
        for selector in ["selector-trigger", item] {
            let at = visual.debug_bounds(selector).expect(selector).center();
            visual.simulate_click(at, gpui::Modifiers::none());
            visual.run_until_parked();
            visual.update(|w, cx| {
                let _ = w.draw(cx);
            });
        }
    }

    /// Exercise both registry paths used by the detached window.
    pub(in crate::panels) fn detached<P: gpui::Render>(&mut self, name: &str) -> gpui::Entity<P> {
        use crate::panels::registry;
        use moon_core::config::presets::ids::{is_copy, kind_of};
        self.step(|b, w, cx| {
            let content = if is_copy(name) {
                registry::build_copy(
                    kind_of(name).expect("known panel"),
                    b,
                    &instance(name),
                    &moon_ui::PanelInfo::panel(serde_json::json!({})),
                    true,
                    w,
                    cx,
                )
                .content
            } else {
                registry::find(name)
                    .expect("panel")
                    .build_detached(b, "UNIT_01", w, cx)
            };
            content
                .view
                .downcast::<P>()
                .unwrap_or_else(|_| panic!("wrong panel type for {name}"))
        })
    }
}

thread_local! {
    static SCOPE_LABEL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Observe the actual localized caption at the trigger, before MoonUI erases its type.
pub(in crate::panels) fn record_scope_label(label: &str) {
    SCOPE_LABEL.set(Some(label.to_string()));
}

/// Draw the copy through the production dock factory, including its scope control.
fn copy_caption(t: &mut PanelTest, name: &str) -> String {
    use moon_core::config::presets::ids::kind_of;
    let panel = t.step(|b, w, cx| {
        crate::panels::registry::build_copy(
            kind_of(name).expect("known panel"),
            b,
            &instance(name),
            &moon_ui::PanelInfo::panel(serde_json::json!({})),
            false,
            w,
            cx,
        )
        .content
        .view
    });
    SCOPE_LABEL.set(None);
    t.draw_panel(panel);
    SCOPE_LABEL.take().expect(name)
}

/// A restricted Overview is never labelled as an unrestricted group or as one core.
#[test]
fn table_regression_pair_captions() {
    with_panel(
        concat!(module_path!(), "::table_regression_pair_captions"),
        |t| {
            let _locale = crate::test_locale::force("en");
            t.rail(999);
            for name in [
                "Orders~ab12",
                "Assets~ab12",
                "Alerts~ab12",
                "Report~ab12",
                "Log~ab12",
            ] {
                let table = serde_json::json!({"cores":{"uids":[1,3]}});
                let settings = if name == "Report~ab12" {
                    serde_json::json!({"kind":"report","table":table})
                } else {
                    serde_json::json!({"kind":"table","cores":{"uids":[1,3]}})
                };
                t.publish(name, serde_json::json!({"settings":settings}));
                let expected = if name == "Log~ab12" {
                    "2 cores"
                } else {
                    "Cores: 2"
                };
                assert_eq!(copy_caption(t, name), expected, "{name}");
            }
        },
    );
}

/// An empty intersection must still identify the rail that excludes the configured Log.
#[test]
fn table_follow_log_rail_caption() {
    with_panel(
        concat!(module_path!(), "::table_follow_log_rail_caption"),
        |t| {
            t.rail(1);
            t.publish(
                "Log~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[2]}}}),
            );
            assert_eq!(copy_caption(t, "Log~ab12"), "CORE_A");
        },
    );
}

/// A saved pick with no available members must not check All on an empty Assets table.
#[test]
fn table_regression_assets_stopped() {
    with_panel(
        concat!(module_path!(), "::table_regression_assets_stopped"),
        |t| {
            let _locale = crate::test_locale::force("en");
            t.publish(
                "Assets~ab12",
                serde_json::json!({"settings":{"kind":"table","cores":{"uids":[77]}}}),
            );
            assert_eq!(copy_caption(t, "Assets~ab12"), "Cores: 0");
        },
    );
}
