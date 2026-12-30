//! Compare what independent chart engines actually received, including hidden Settings changes.

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};
use moon_core::config::{UiThemeMode, WorkspaceMode};
use moon_ui::{MoonPalette, Root};

use super::super::ChartPanel;
use crate::{Backend, design::window_look, test_support::fixtures};

mod marks;

/// A rail or scope notification belongs to all panels. Only an actual change of the
/// owning workspace's look justifies rebuilding the full chart settings on that path.
#[test]
fn workspace_revision_only_rebuilds_an_affected_chart_signature() {
    use super::super::settings_sig::BUILDS;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_revision_only_rebuilds_an_affected_chart_signature"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(11, cx));
                let panels = [Some("UNIT_01"), Some("UNIT_02"), None].map(|group| {
                    app.new(|cx| {
                        ChartPanel::new_main(
                            backend.clone(),
                            group.map(str::to_owned),
                            None,
                            0.,
                            Default::default(),
                            cx,
                        )
                    })
                });
                let revision = backend.read_with(&app, |b, _| b.workspace_revision());
                let notify = |cx: &mut TestAppContext| {
                    BUILDS.set(0);
                    revision.update(cx, |_, cx| cx.notify());
                    BUILDS.get()
                };
                assert_eq!(notify(&mut app), 0);
                let choose = |cx: &mut TestAppContext, mode| {
                    backend.update(cx, |b, _| {
                        let workspace = b.workspace_mode("UNIT_01");
                        b.window_looks
                            .entry("UNIT_01".into())
                            .or_default()
                            .set(workspace, window_look::Look::new(mode, None));
                    });
                };
                choose(&mut app, Some(UiThemeMode::Obsidian));
                assert_eq!(notify(&mut app), 1);
                let look = |index: usize| {
                    panels[index].read_with(&app, |p, _| p.settings_sig.presentation)
                };
                assert_eq!(
                    look(0),
                    window_look::Look::new(Some(UiThemeMode::Obsidian), None)
                );
                assert_eq!(look(1), window_look::Look::default());
                assert_eq!(notify(&mut app), 0);
                choose(&mut app, None);
                assert_eq!(notify(&mut app), 1);
                assert_eq!(
                    panels[0].read_with(&app, |p, _| p.settings_sig.presentation),
                    window_look::Look::default()
                );
                drop(panels);
                app.quit();
            })
        },
    );
}

/// Common chrome and zoom already repaint through MoonUI. With identical chart settings
/// neither may schedule the trace and history work that a chart-settings change requires.
#[test]
fn workspace_look_common_zoom_and_chrome_leave_chart_queries_alone() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::workspace_look_common_zoom_and_chrome_leave_chart_queries_alone"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, _| {
                b.config.ui_theme_mode = UiThemeMode::Dark;
                b.config.ui_scale = 1.;
            });
            let panel = cx.new(|cx| {
                ChartPanel::new_main(
                    backend.clone(),
                    Some("UNIT_01".into()),
                    None,
                    0.,
                    Default::default(),
                    cx,
                )
            });
            for (mode, scale) in [(UiThemeMode::Dark, 2.), (UiThemeMode::Graphite, 2.)] {
                backend.update(cx, |b, _| {
                    b.config.ui_theme_mode = mode;
                    b.config.ui_scale = scale;
                });
                panel.update(cx, |p, cx| {
                    let signature = p.chart_settings_sig(backend.read(cx));
                    assert!(
                        signature == p.settings_sig,
                        "common chrome or scale changed data inputs"
                    );
                    assert!(!p.apply_settings_signature(signature, cx));
                });
            }
        },
    );
}

/// Main and numbered stacks pass a saved seed to new charts even between an appearance
/// switch and the next draw. Inspect both engines before the first render can repair it.
#[test]
fn workspace_look_supersedes_the_stacks_old_seed() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::workspace_look_supersedes_the_stacks_old_seed"
        ),
        1,
        |backend, cx| {
            let group = "UNIT_01";
            let seed = backend.update(cx, |b, _| {
                b.config.ui_theme_mode = UiThemeMode::Light;
                b.config.theme.light.bg = [212, 220, 229];
                b.config.theme.obsidian.bg = [12, 14, 17];
                let mode = b.workspace_mode(group);
                b.window_looks
                    .entry(group.into())
                    .or_default()
                    .modes
                    .insert(
                        mode,
                        window_look::Look::new(Some(UiThemeMode::Obsidian), None),
                    );
                b.config.chart_theme().clone()
            });
            let main = cx.new(|cx| {
                ChartPanel::new_main(
                    backend.clone(),
                    Some(group.into()),
                    None,
                    0.,
                    seed.clone(),
                    cx,
                )
            });
            let add = cx.new(|cx| {
                ChartPanel::new_addto(
                    backend.clone(),
                    group.into(),
                    1,
                    0.,
                    seed,
                    moon_core::config::ChartTabKind::AddTo,
                    cx,
                )
            });
            for panel in [main, add] {
                assert_eq!(panel.read(cx).chart.drawn_styles().0.bg, [12, 14, 17]);
            }
        },
    );
}

/// A chart with its own native window and a genuine chart settings observer.
fn chart(
    app: &mut TestAppContext,
    backend: &Entity<Backend>,
    group: &'static str,
) -> (Entity<ChartPanel>, VisualTestContext) {
    let mut panel = None;
    let handle = app.open_window(size(px(1600.), px(1000.)), |window, cx| {
        window_look::bind(backend, group, window, cx);
        let view = cx.new(|cx| {
            ChartPanel::new_main(
                backend.clone(),
                Some(group.into()),
                Some((if group == "UNIT_02" { 11 } else { 1 }, "XALPHAUSDT".into())),
                0.,
                Default::default(),
                cx,
            )
        });
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    (
        panel.expect("chart"),
        VisualTestContext::from_window(handle.into(), app),
    )
}

/// Read the driver's input, rather than asking the selector which table it would choose.
fn check(
    (panel, visual): &mut (Entity<ChartPanel>, VisualTestContext),
    expected_bg: [u8; 3],
    expected_buy: [u8; 3],
    expected_palette: MoonPalette,
    zoom: f32,
) {
    visual.simulate_frame();
    visual.simulate_frame();
    visual.update(|window, cx| {
        let chart = panel.read(cx);
        let (theme, orders, palette) = chart.chart.drawn_styles();
        assert_eq!(theme.bg, expected_bg, "retained chart ground");
        assert_eq!(orders.buy.color, expected_buy, "retained order line");
        assert_eq!(palette, expected_palette);
        assert_eq!(MoonPalette::active(cx), expected_palette);
        assert_eq!(window.content_zoom(), zoom);
        let header = chart.shot_inputs(chart.backend.read(cx));
        assert_eq!(header.bg, expected_bg, "header follows the painted surface");
        assert_eq!(header.text, theme.axis_label);
        assert_eq!(
            chart.settings_sig.theme.bg, expected_bg,
            "the observer agrees with the renderer"
        );
    });
}

/// Selecting colours by the app's mode or by light/dark alone loses Obsidian. Reading
/// the draft for line styles would then leak uncommitted changes across workspaces.
#[test]
fn workspace_look_reaches_the_frame_its_orders_and_its_header() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_reaches_the_frame_its_orders_and_its_header"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(11, cx));
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Light;
                    b.config.ui_scale = 1.;
                    b.config.theme.light.bg = [210, 221, 232];
                    b.config.theme.obsidian.bg = [11, 12, 13];
                    b.config.orders.light.buy.color = [12, 113, 24];
                    b.config.orders.dark.buy.color = [18, 231, 141];
                    crate::install_moon_theme_for_config(&b.config, cx);
                    b.layout
                        .workspace_mode_by_group
                        .insert("UNIT_01".into(), WorkspaceMode::Classic);
                    b.window_looks
                        .entry("UNIT_01".into())
                        .or_default()
                        .modes
                        .insert(
                            WorkspaceMode::Classic,
                            window_look::Look::new(Some(UiThemeMode::Obsidian), Some(2.)),
                        );
                });
                let mut common = chart(&mut app, &backend, "UNIT_02");
                let mut own = chart(&mut app, &backend, "UNIT_01");
                check(
                    &mut common,
                    [210, 221, 232],
                    [12, 113, 24],
                    MoonPalette::LIGHT,
                    1.,
                );
                check(
                    &mut own,
                    [11, 12, 13],
                    [18, 231, 141],
                    MoonPalette::OBSIDIAN,
                    2.,
                );
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Graphite;
                    b.config.theme.dark.bg = [23, 34, 45];
                    crate::install_moon_theme_for_config(&b.config, cx);
                    cx.notify();
                });
                check(
                    &mut common,
                    [23, 34, 45],
                    [18, 231, 141],
                    MoonPalette::GRAPHITE,
                    1.,
                );
                check(
                    &mut own,
                    [11, 12, 13],
                    [18, 231, 141],
                    MoonPalette::OBSIDIAN,
                    2.,
                );
                backend.update(&mut app, |b, cx| {
                    let mut draft = b.config.clone();
                    draft.ui_theme_mode = UiThemeMode::Dark;
                    draft.theme.dark.bg = [44, 55, 66];
                    draft.theme.obsidian.bg = [91, 92, 93];
                    draft.orders.dark.buy.color = [6, 117, 118];
                    crate::install_moon_theme_for_config(&draft, cx);
                    b.preview = Some(draft);
                    cx.notify();
                });
                check(
                    &mut common,
                    [44, 55, 66],
                    [6, 117, 118],
                    MoonPalette::default(),
                    1.,
                );
                check(
                    &mut own,
                    [11, 12, 13],
                    [18, 231, 141],
                    MoonPalette::OBSIDIAN,
                    2.,
                );
                // A scale-only edit must invalidate a quiet chart with identical colours.
                let before = own.0.read_with(&app, |p, _| p.settings_sig.clone());
                backend.update(&mut app, |b, cx| {
                    b.window_looks
                        .get_mut("UNIT_01")
                        .expect("group")
                        .modes
                        .insert(
                            WorkspaceMode::Classic,
                            window_look::Look::new(Some(UiThemeMode::Obsidian), Some(1.5)),
                        );
                    cx.notify();
                });
                assert!(own.0.read_with(&app, |p, _| p.settings_sig != before));
                check(
                    &mut own,
                    [11, 12, 13],
                    [18, 231, 141],
                    MoonPalette::OBSIDIAN,
                    1.5,
                );
                backend.update(&mut app, |b, cx| {
                    b.window_looks
                        .get_mut("UNIT_01")
                        .expect("group")
                        .modes
                        .clear();
                    cx.notify();
                });
                check(
                    &mut own,
                    [44, 55, 66],
                    [6, 117, 118],
                    MoonPalette::default(),
                    1.,
                );
                drop((common, own));
                app.quit();
            })
        },
    );
}
