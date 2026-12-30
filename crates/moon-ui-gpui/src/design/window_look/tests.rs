//! An ordinary workspace and two types of child, sharing a live backend with a second workspace.

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    WindowHandle, point, px, size,
};
use moon_core::config::{UiThemeMode, WorkspaceMode};
use moon_ui::{MoonPalette, MoonTheme, Root};

use super::Look;
use crate::Backend;
use crate::shell::Shell;
use crate::test_support::fixtures;
use crate::window::detached::{self, DetachedSpec};

mod readers;

const OWNER: &str = "UNIT_01";
const PEER: &str = "UNIT_02";

/// With no active cores the fallback still owns an appearance even when closed. A disabled
/// configured group survives too, while a deleted name must be safe to reuse immediately.
#[test]
fn workspace_look_keeps_the_fallback_until_an_active_group_replaces_it() {
    fixtures::with_visual_backend(
        concat!(
            module_path!(),
            "::workspace_look_keeps_the_fallback_until_an_active_group_replaces_it"
        ),
        1,
        |backend, cx| {
            backend.update(cx, |b, cx| {
                let look = Look::new(Some(UiThemeMode::Obsidian), Some(1.5));
                for group in [OWNER, PEER, "default"] {
                    b.window_looks
                        .entry(group.into())
                        .or_default()
                        .modes
                        .insert(WorkspaceMode::Classic, look);
                }
                b.config.servers[0].active = false;
                b.publish_workspace_window_change(&[], cx);
                assert_eq!(b.look_of("default", WorkspaceMode::Classic), look);
                assert_eq!(b.look_of(OWNER, WorkspaceMode::Classic), look);
                assert!(!b.window_looks.contains_key(PEER));
                b.config.servers[0].active = true;
                b.publish_workspace_window_change(&[], cx);
                assert!(!b.window_looks.contains_key("default"));
                assert_eq!(b.look_of(OWNER, WorkspaceMode::Classic), look);
            });
        },
    );
}

/// Reusing an inactive name is different from closing and reopening a configured window.
#[test]
fn workspace_look_expires_only_when_the_group_is_removed() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_expires_only_when_the_group_is_removed"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = setup(&mut app);
                choose(&mut app, &backend, Some(UiThemeMode::Obsidian), Some(2.));
                let owner = workspace(&mut app, &backend, OWNER);
                assert_eq!(appearance(&app, owner).1, 2.);
                backend.update(&mut app, |b, cx| {
                    b.close_group_window(owner.window_id(), cx)
                        .expect("registered owner");
                    b.publish_workspace_window_change(&[], cx);
                    assert_eq!(b.workspace_look(OWNER).zoom(cx), 2.);
                });
                owner
                    .update(&mut app, |_, window, _| window.remove_window())
                    .unwrap();
                app.run_until_parked();
                backend.update(&mut app, |b, cx| {
                    b.config.servers.retain(|server| server.group != OWNER);
                    // No live window of this name was left for Settings to put on its close list.
                    b.publish_workspace_window_change(&[], cx);
                    assert!(!b.window_looks.contains_key(OWNER));
                    b.config.servers = fixtures::app_config(11).servers;
                    assert_eq!(b.workspace_look(OWNER), Look::default());
                });
                app.quit();
            })
        },
    );
}

/// A repaired scale must compare equal to itself and give the same answer for a first size
/// and for the content. The common policy deliberately accepts positive out-of-slider values.
#[gpui::test]
fn workspace_look_repairs_scale_before_storage(cx: &mut TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(moon_ui::MoonThemeConfig::moon_light().with_zoom(1.5), cx);
        assert_eq!(Look::default().zoom(cx), 1.5);
        for raw in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1., 0., 0.1, 7.] {
            let look = Look::new(None, Some(raw));
            let expected = moon_core::config::repair_ui_scale(raw);
            assert_eq!(look, Look::new(None, Some(expected)));
            assert_eq!(look.zoom(cx), expected);
            assert_eq!(
                MoonTheme::from_config(look.config(cx).expect("explicit scale"))
                    .scale
                    .zoom,
                expected
            );
        }
    });
}

/// Mount the real workspace without requiring an OS monitor or native frame handle.
fn workspace(
    app: &mut TestAppContext,
    backend: &Entity<Backend>,
    group: &str,
) -> WindowHandle<Root> {
    let handle = app.open_window(size(px(4000.), px(1800.)), |window, cx| {
        let view = cx.new(|cx| {
            Shell::new(
                backend.clone(),
                group.into(),
                None,
                0.,
                Default::default(),
                window,
                cx,
            )
        });
        Root::new(view, window, cx)
    });
    backend.update(app, |b, _| {
        b.group_windows.insert(group.into(), handle);
    });
    handle
}

/// Deliver both the update and the frame that applies the pending window geometry.
fn appearance(app: &TestAppContext, handle: WindowHandle<Root>) -> (MoonPalette, f32, f32, f32) {
    let mut visual = VisualTestContext::from_window(handle.into(), app);
    visual.run_until_parked();
    visual.simulate_frame();
    visual.simulate_frame();
    let look = visual.update(|window, cx| {
        (
            MoonPalette::active(cx),
            MoonTheme::content_zoom(cx),
            window.scale_factor(),
            f32::from(window.viewport_size().width),
        )
    });
    handle
        .read_with(app, |root, cx| {
            let view = root.view();
            let (mut ground, expected) = if let Ok(shell) = view.clone().downcast::<Shell>() {
                (shell.read(cx).retained_ground(), look.0.shell)
            } else if let Ok(host) = view
                .clone()
                .downcast::<crate::chart_tabs::DetachedChartHost>()
            {
                (host.read(cx).retained_ground(), look.0.chart_bg)
            } else {
                let Ok(panel) = view.clone().downcast::<detached::DetachedWindow>() else {
                    panic!("unexpected window root")
                };
                (panel.read(cx).retained_ground(), look.0.shell)
            };
            assert_eq!(
                ground.update(expected),
                None,
                "native clear colour has already caught up"
            );
        })
        .unwrap();
    look
}

/// The common app starts Light. Synthetic workspaces have no preset that supplies a look.
fn setup(app: &mut TestAppContext) -> Entity<Backend> {
    app.update(moon_ui::init);
    // The eleventh synthetic core starts the second group.
    let backend = app.update(|cx| fixtures::backend_with_cores(11, cx));
    backend.update(app, |b, cx| {
        *b.session.store_mut() = fixtures::core_store(11, 0, 0, 0, 0);
        b.config.ui_theme_mode = UiThemeMode::Light;
        b.config.ui_scale = 1.;
        crate::install_moon_theme_for_config(&b.config, cx);
        for group in [OWNER, PEER] {
            b.layout
                .workspace_mode_by_group
                .insert(group.into(), WorkspaceMode::Classic);
        }
    });
    app.update(|cx| crate::persistence::dock_persist::register_panels(cx, backend.clone(), 0.));
    backend
}

/// Publish a runtime choice as a preset application would, leaving the profile untouched.
fn choose(
    app: &mut TestAppContext,
    backend: &Entity<Backend>,
    theme: Option<UiThemeMode>,
    scale: Option<f32>,
) {
    backend.update(app, |b, cx| {
        b.window_looks
            .entry(OWNER.into())
            .or_default()
            .modes
            .insert(WorkspaceMode::Classic, Look::new(theme, scale));
        cx.notify();
    });
}

/// A global write or a caller's ambient theme must not leak into another group or a tool.
/// Detached windows opened before and after the switch must agree with their owner.
#[test]
fn workspace_look_follows_its_owner_and_returns_to_common() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_follows_its_owner_and_returns_to_common"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = setup(&mut app);
                let peer = workspace(&mut app, &backend, PEER);
                let owner = workspace(&mut app, &backend, OWNER);
                let initial = appearance(&app, peer);
                assert!(initial.0.is_light());
                assert_eq!(initial.1, 1.);
                assert_eq!(appearance(&app, owner), initial);
                let chart = crate::chart_tabs::tests::pointer_target::detached_root(
                    &mut app,
                    backend.clone(),
                    &[(1, "XALPHAUSDT")],
                );
                choose(&mut app, &backend, Some(UiThemeMode::Obsidian), Some(2.));
                let own = appearance(&app, owner);
                let obsidian = MoonTheme::from_config(moon_ui::MoonThemeConfig::moon_obsidian());
                assert_eq!(own.0, obsidian.palette, "owner uses Obsidian");
                assert_eq!((own.1, own.2, own.3), (2., initial.2 * 2., initial.3 / 2.));
                assert_eq!(appearance(&app, peer), initial);
                let tool = owner
                    .update(&mut app, |_, _, cx| {
                        assert_eq!(
                            super::common_zoom(cx),
                            1.,
                            "tools opened here keep the common zoom"
                        );
                        cx.open_window(Default::default(), |window, cx| {
                            let body = cx.new(|_| gpui::Empty);
                            cx.new(|cx| Root::new(body, window, cx))
                        })
                        .expect("tool window")
                    })
                    .unwrap();
                let mut tool = VisualTestContext::from_window(tool.into(), &app);
                tool.simulate_frame();
                tool.update(|window, cx| {
                    assert_eq!(
                        (MoonPalette::active(cx), window.content_zoom()),
                        (initial.0, 1.)
                    );
                });

                let mut spec = DetachedSpec::new(OWNER.into(), "Orders".into());
                let panel = app
                    .update(|cx| detached::spawn(cx, &backend, &mut spec, None, None))
                    .expect("detached panel");
                assert_eq!(
                    spec.h, 1040,
                    "the owner doubles the first height before fitting the display"
                );
                let later = crate::chart_tabs::tests::pointer_target::detached_root(
                    &mut app,
                    backend.clone(),
                    &[(1, "XBETAUSDT")],
                );
                for handle in [chart, panel, later] {
                    let (palette, zoom, ..) = appearance(&app, handle);
                    assert_eq!((palette, zoom), (own.0, 2.));
                }
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Graphite;
                    b.config.ui_scale = 1.25;
                    crate::install_moon_theme_for_config(&b.config, cx);
                    cx.notify();
                });
                assert_eq!(appearance(&app, owner), own);
                let common = appearance(&app, peer);
                assert_eq!(
                    common.0,
                    MoonTheme::from_config(moon_ui::MoonThemeConfig::moon_graphite()).palette
                );
                assert_eq!(common.1, 1.25);
                backend.update(&mut app, |b, cx| {
                    let mut draft = b.config.clone();
                    draft.ui_theme_mode = UiThemeMode::Light;
                    draft.ui_scale = 1.5;
                    crate::install_moon_theme_for_config(&draft, cx);
                    b.preview = Some(draft);
                    cx.notify();
                });
                assert_eq!(appearance(&app, owner), own);
                let draft = appearance(&app, peer);
                assert_eq!((draft.0, draft.1), (initial.0, 1.5));
                choose(&mut app, &backend, None, None);
                assert_eq!(
                    appearance(&app, owner),
                    draft,
                    "including device and viewport pixels"
                );
                for handle in [chart, panel, later] {
                    let (palette, zoom, ..) = appearance(&app, handle);
                    assert_eq!((palette, zoom), (draft.0, draft.1));
                }
                app.quit();
            })
        },
    );
}

/// Send a platform click at the last size cell and check which order amount it selected.
#[test]
fn workspace_look_places_the_size_field_under_the_pointer() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_places_the_size_field_under_the_pointer"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                let backend = setup(&mut app);
                choose(&mut app, &backend, Some(UiThemeMode::Obsidian), Some(2.));
                let owner = workspace(&mut app, &backend, OWNER);
                let mut view = VisualTestContext::from_window(owner.into(), &app);
                assert_eq!(appearance(&app, owner).1, 2.);
                // A cached child replays hitboxes but not GPUI's debug selectors.
                // Read the painted rectangle, then click it after an ordinary frame.
                view.update(|window, _| window.refresh());
                view.simulate_frame();
                let strip = view
                    .debug_bounds("toolbar-size-caption")
                    .expect("size strip");
                let at = point(strip.right() - px(12.), strip.center().y);
                view.simulate_frame();
                let selected =
                    || backend.read_with(&app, |b, _| b.write_aligned_order_sizes(OWNER).1);
                assert_ne!(selected(), 5);
                view.simulate_click(at.map(|p| p * 2.), Modifiers::none());
                assert_eq!(selected(), 5, "the sixth size cell owns this click");
                app.quit();
            })
        },
    );
}

/// Either axis may inherit. Pinning the inherited half when composing the config would
/// leave the window on the old common theme or zoom after the next Settings change.
#[test]
fn workspace_look_resolves_each_axis_and_mode_independently() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_resolves_each_axis_and_mode_independently"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = setup(&mut app);
                choose(&mut app, &backend, None, Some(2.));
                let owner = workspace(&mut app, &backend, OWNER);
                let (light, zoom, ..) = appearance(&app, owner);
                assert!(light.is_light());
                assert_eq!(zoom, 2.);
                backend.update(&mut app, |b, cx| {
                    b.config.ui_theme_mode = UiThemeMode::Dark;
                    b.config.ui_scale = 1.25;
                    crate::install_moon_theme_for_config(&b.config, cx);
                });
                let (dark, zoom, ..) = appearance(&app, owner);
                assert!(!dark.is_light());
                assert_eq!(zoom, 2.);
                choose(&mut app, &backend, Some(UiThemeMode::Light), None);
                assert_eq!(appearance(&app, owner).1, 1.25);
                backend.update(&mut app, |b, cx| {
                    b.config.ui_scale = 1.5;
                    crate::install_moon_theme_for_config(&b.config, cx);
                });
                let (palette, zoom, ..) = appearance(&app, owner);
                assert_eq!((palette, zoom), (light, 1.5));
                backend.update(&mut app, |b, cx| {
                    assert!(b.set_workspace_mode(OWNER, WorkspaceMode::AutoTrading, cx));
                });
                let (palette, zoom, ..) = appearance(&app, owner);
                assert_eq!((palette, zoom), (dark, 1.5));
                app.quit();
            })
        },
    );
}

/// A divider or an order must finish in the coordinates it was grabbed in. A lost
/// release or a closing child must not keep the next choice waiting indefinitely.
#[test]
fn workspace_look_waits_for_release_and_recovers_lost_capture() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_waits_for_release_and_recovers_lost_capture"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = setup(&mut app);
                let owner = workspace(&mut app, &backend, OWNER);
                let initial = appearance(&app, owner);
                let mut view = VisualTestContext::from_window(owner.into(), &app);
                let pos = point(px(3.), px(3.));
                view.simulate_mouse_down(pos, MouseButton::Left, Modifiers::none());
                choose(&mut app, &backend, Some(UiThemeMode::Obsidian), Some(2.));
                assert_eq!(
                    appearance(&app, owner),
                    initial,
                    "a held press still owns its coordinates"
                );
                choose(&mut app, &backend, None, Some(1.5));
                view.simulate_mouse_down(pos, MouseButton::Middle, Modifiers::none());
                view.simulate_mouse_up(pos, MouseButton::Left, Modifiers::none());
                assert_eq!(
                    appearance(&app, owner),
                    initial,
                    "a second button is still down"
                );
                view.simulate_mouse_up(pos, MouseButton::Middle, Modifiers::none());
                assert_eq!(
                    appearance(&app, owner).1,
                    1.5,
                    "only the latest request wins"
                );
                view.simulate_mouse_down(pos, MouseButton::Right, Modifiers::none());
                choose(&mut app, &backend, None, Some(2.));
                assert_eq!(appearance(&app, owner).1, 1.5);
                view.simulate_mouse_move(pos, None, Modifiers::none());
                assert_eq!(appearance(&app, owner).1, 2., "release outside the host");
                let chart = crate::chart_tabs::tests::pointer_target::detached_root(
                    &mut app,
                    backend.clone(),
                    &[(1, "XALPHAUSDT")],
                );
                let mut child = VisualTestContext::from_window(chart.into(), &app);
                child.simulate_mouse_down(pos, MouseButton::Middle, Modifiers::none());
                choose(&mut app, &backend, None, None);
                assert_eq!(appearance(&app, chart).1, 2.);
                child.update(|window, _| window.remove_window());
                assert_eq!(
                    appearance(&app, owner),
                    initial,
                    "the closed host no longer holds the group"
                );
                app.quit();
            })
        },
    );
}
