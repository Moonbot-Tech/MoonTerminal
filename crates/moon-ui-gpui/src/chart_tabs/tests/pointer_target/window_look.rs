//! Window look changes on a live stack and first-detach sizing outside its ambient window.

use gpui::{AppContext as _, px, size};
use moon_core::config::{ChartBucket, ChartTabKind, UiThemeMode, WorkspaceMode};
use moon_ui::MoonPalette;

use super::{FIRST, GROUP, Stand, Tab, with_cores};
use crate::chart_tabs::stack::{ChartStackEntry, SlotOwner};
use crate::design::window_look::Look;
use crate::panels::ChartPanel;

impl super::ChartTabs {
    /// Keep a real numbered slot in the dock when the editor borrows the unchanged chart.
    pub(crate) fn held_example(
        &mut self,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Entity<ChartPanel> {
        let stack = self.restored_add_stack(7, ChartBucket::Shared, cx);
        let chart = stack.update(cx, |s, cx| {
            s.set_arrival_frame(Some(false), Some(true), cx);
            super::fill(s, &[(1, "XALPHAUSDT")], cx);
            s.chart_panels().next().expect("numbered slot").clone()
        });
        self.watch_regular_stack_target(&stack, cx);
        self.add.push((7, ChartBucket::Shared, stack));
        self.active = Tab::Add(7, ChartBucket::Shared);
        self.sync_inactive_chart_visibility(cx);
        self.sync_main_chart_target(cx);
        cx.notify();
        chart
    }
}

/// A saved hold setting is applied before the editor mounts its snapshot. Neither the
/// first draw with an empty colour cache nor a subsequent restyle is a live arrival.
#[test]
fn workspace_look_never_arms_a_preview_arrival() {
    with_cores(
        concat!(
            module_path!(),
            "::workspace_look_never_arms_a_preview_arrival"
        ),
        |app, backend| {
            let mut stand = Stand::group(app, backend.clone());
            let (stack, panel) = stand.tabs(|tabs, cx| {
                let stack = tabs.restored_add_stack(5, ChartBucket::Shared, cx);
                let target = (FIRST.0, FIRST.1.to_owned());
                let panel = cx.new(|cx| {
                    ChartPanel::preview(
                        backend.clone(),
                        GROUP,
                        &target,
                        Some(5),
                        ChartTabKind::AddTo,
                        cx,
                    )
                });
                let entry =
                    ChartStackEntry::new(target.0, target.1, panel.clone(), SlotOwner::Reader);
                stack.update(cx, |s, cx| {
                    s.set_arrival_frame(Some(false), Some(true), cx);
                    s.show_preview(vec![entry], cx);
                });
                tabs.add.push((5, ChartBucket::Shared, stack.clone()));
                (stack, panel)
            });
            stand.show(Tab::Add(5, ChartBucket::Shared));
            assert_eq!(
                panel.read_with(app, |p, _| p.held_arrival()),
                None,
                "first preview draw"
            );
            stack.update(app, |s, cx| s.set_arrival_frame(Some(true), Some(true), cx));
            stand.draw();
            assert_eq!(
                panel.read_with(app, |p, _| p.held_arrival()),
                None,
                "preview restyle"
            );
        },
    );
}

/// An ordinary detection has no persistent border. Its in-flight colour and contrast
/// still follow the visible chart, with the original expiry time.
#[test]
fn workspace_look_restyles_the_running_pulse_without_a_hold() {
    with_cores(
        concat!(
            module_path!(),
            "::workspace_look_restyles_the_running_pulse_without_a_hold"
        ),
        |app, backend| {
            backend.update(app, |b, cx| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.config.ui_theme_mode = UiThemeMode::Light;
                b.config.theme.light.bg = [255; 3];
                b.config.theme.obsidian.bg = [0; 3];
                b.config
                    .servers
                    .iter_mut()
                    .find(|s| s.id == FIRST.0)
                    .unwrap()
                    .color = [255; 3];
                crate::install_moon_theme_for_config(&b.config, cx);
            });
            let mut stand = Stand::group(app, backend.clone());
            let stack = stand.add_tab(5, &[FIRST]);
            let panel = stack.read_with(app, |s, _| s.chart_panels().next().unwrap().clone());
            let rgba = crate::chartdx::types::accent_rgb4;
            let (stamp, light) =
                panel.read_with(app, |p, _| p.transient_arrival().expect("new pulse"));
            assert_eq!(light, rgba(MoonPalette::LIGHT.accent));
            let choose = |app: &mut gpui::TestAppContext, theme| {
                backend.update(app, |b, cx| {
                    b.window_looks
                        .entry(GROUP.into())
                        .or_default()
                        .set(WorkspaceMode::Classic, Look::new(theme, None));
                    cx.notify();
                });
            };
            choose(app, Some(UiThemeMode::Obsidian));
            stand.draw();
            assert_eq!(
                panel.read_with(app, |p, _| p.transient_arrival()),
                Some((stamp, rgba(MoonPalette::OBSIDIAN.accent)))
            );
            stack.update(app, |s, cx| s.set_arrival_frame(Some(true), None, cx));
            stand.draw();
            assert_eq!(
                panel.read_with(app, |p, _| p.transient_arrival()),
                Some((stamp, [1.; 4]))
            );
            choose(app, None);
            stand.draw();
            let (after, lifted) = panel.read_with(app, |p, _| p.transient_arrival().unwrap());
            assert_eq!(after, stamp);
            assert_ne!(lifted, [1.; 4]);
            stack.update(app, |s, cx| s.set_arrival_flash(Some(false), cx));
            choose(app, Some(UiThemeMode::Obsidian));
            stand.draw();
            assert!(panel.read_with(app, |p, _| p.transient_arrival().is_none()));
        },
    );
}

/// Read the held stroke back from the GPU pass. Restyling an existing arrival must neither
/// restart its pulses nor need another detect, even if the tab was hidden for the switch.
#[test]
fn workspace_look_restyles_the_held_arrival_without_restarting_it() {
    with_cores(
        concat!(
            module_path!(),
            "::workspace_look_restyles_the_held_arrival_without_restarting_it"
        ),
        |app, backend| {
            backend.update(app, |b, cx| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.config.ui_theme_mode = UiThemeMode::Light;
                b.config.theme.light.bg = [255; 3];
                b.config.theme.obsidian.bg = [0; 3];
                b.config
                    .servers
                    .iter_mut()
                    .find(|s| s.id == FIRST.0)
                    .unwrap()
                    .color = [255; 3];
                crate::install_moon_theme_for_config(&b.config, cx);
            });
            let mut stand = Stand::group(app, backend.clone());
            let stack = stand.add_tab(5, &[FIRST]);
            let panel = stack.update(app, |s, cx| {
                s.set_arrival_frame(Some(false), Some(true), cx);
                s.chart_panels().next().expect("active slot").clone()
            });
            stand.draw();
            let (stamp, light) =
                panel.read_with(app, |p, _| p.held_arrival().expect("held stroke"));
            let rgba = crate::chartdx::types::accent_rgb4;
            assert_eq!(light, rgba(MoonPalette::LIGHT.accent));
            let choose = |app: &mut gpui::TestAppContext, theme| {
                backend.update(app, |b, cx| {
                    b.window_looks
                        .entry(GROUP.into())
                        .or_default()
                        .modes
                        .insert(WorkspaceMode::Classic, Look::new(theme, None));
                    cx.notify();
                });
            };
            choose(app, Some(UiThemeMode::Obsidian));
            stand.draw();
            assert_eq!(
                panel.read_with(app, |p, _| p.held_arrival()),
                Some((stamp, rgba(MoonPalette::OBSIDIAN.accent))),
                "held accent follows the active look"
            );
            stack.update(app, |s, cx| s.set_arrival_frame(Some(true), Some(true), cx));
            stand.draw();
            assert_eq!(
                panel.read_with(app, |p, _| p.held_arrival()),
                Some((stamp, [1.; 4]))
            );
            stand.show(Tab::Main);
            choose(app, None);
            stand.show(Tab::Add(5, ChartBucket::Shared));
            let (after, lifted) =
                panel.read_with(app, |p, _| p.held_arrival().expect("restored stroke"));
            assert_eq!(after, stamp);
            assert_ne!(
                lifted, [1.; 4],
                "white must be lifted against the white chart"
            );
            stack.update(app, |s, cx| s.set_arrival_flash(Some(false), cx));
            choose(app, Some(UiThemeMode::Obsidian));
            stand.draw();
            assert_eq!(panel.read_with(app, |p, _| p.held_arrival()), None);
        },
    );
}

/// A fresh tab uses the group's zoom even when no owner is ambient. Keep the
/// requested dimensions below the test monitor's work area to avoid fitting.
#[test]
fn workspace_look_sizes_the_first_detached_chart_from_its_owner() {
    with_cores(
        concat!(
            module_path!(),
            "::workspace_look_sizes_the_first_detached_chart_from_its_owner"
        ),
        |app, backend| {
            backend.update(app, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.window_looks
                    .entry(GROUP.into())
                    .or_default()
                    .modes
                    .insert(WorkspaceMode::Classic, Look::new(None, Some(1.5)));
            });
            let mut stand = Stand::group(app, backend.clone());
            stand.add_tab(5, &[FIRST]);
            let tabs =
                backend.read_with(app, |b, _| b.preset_charts[GROUP].upgrade().expect("tabs"));
            app.update(|cx| {
                assert_eq!(moon_ui::MoonTheme::content_zoom(cx), 1.);
                tabs.update(cx, |tabs, cx| {
                    tabs.detach(Tab::Add(5, ChartBucket::Shared), None, cx)
                });
            });
            let handle = backend.read_with(app, |b, _| {
                b.detached_chart_windows.first().expect("detached chart").1
            });
            handle
                .update(app, |_, window, _| {
                    assert_eq!(window.bounds().size, size(px(1350.), px(930.)));
                    window.remove_window();
                })
                .unwrap();
            app.run_until_parked();
        },
    );
}
