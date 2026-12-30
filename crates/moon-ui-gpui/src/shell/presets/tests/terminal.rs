//! Isolated group windows for preset transitions, detach and restart tests.

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, WindowHandle, px, size};
use moon_core::config::ChartTheme;
use moon_core::config::presets::PresetId;
use moon_core::session::CoreId;
use moon_ui::Root;

use crate::Backend;
use crate::persistence::dock_persist;
use crate::shell::Shell;
use crate::test_support::fixtures;
use crate::window::detached;

/// Read what the shell actually composed before a deferred observer can correct the next frame.
pub(in crate::shell) struct FirstFrame {
    pub palette: moon_ui::MoonPalette,
    pub zoom: f32,
    pub panels: Vec<String>,
}

type FrameProbe = std::rc::Rc<std::cell::OnceCell<FirstFrame>>;

thread_local! {
    /// A peer may render first. Consume the request only in the specified group.
    static NEXT: std::cell::RefCell<Option<(&'static str, FrameProbe)>> = const { std::cell::RefCell::new(None) };
}

/// Arm before a selection or before constructing a new application.
pub(in crate::shell) fn first_frame(group: &'static str) -> FrameProbe {
    let result = FrameProbe::default();
    NEXT.replace(Some((group, result.clone())));
    result
}

/// Capture the palette and zoom from the drawing context, and the actual installed dock.
pub(in crate::shell) fn record_frame(shell: &Shell, window: &gpui::Window, cx: &gpui::App) {
    NEXT.with_borrow_mut(|pending| {
        if pending
            .as_ref()
            .is_some_and(|(group, _)| shell.group == *group)
            && let Some((_, probe)) = pending.take()
        {
            let _ = probe.set(FirstFrame {
                palette: moon_ui::MoonPalette::active(cx),
                zoom: window.content_zoom(),
                panels: shell.preset_pixels(cx).0.panel_names(),
            });
        }
    });
}

/// The normal isolation launcher drops ignored tests and captures benchmark output.
pub(crate) fn ignored(test: &str, body: fn()) {
    const ROOT: &str = "MOON_TEST_DATA_ROOT";
    if std::env::var_os(ROOT).is_some() {
        fixtures::in_own_data_dir(test, || fixtures::on_visual_stack(body));
        return;
    }
    let test = test.split_once("::").expect("test name").1;
    let root = std::env::temp_dir().join(format!(
        "moon-preset-{}-{}",
        std::process::id(),
        test.replace("::", "-")
    ));
    std::fs::create_dir(&root).expect("private profile");
    let result = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--ignored", "--nocapture"])
        .env(ROOT, &root)
        .output();
    std::fs::remove_dir_all(&root).expect("remove private profile");
    let output = result.expect("isolated child");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for line in stdout.lines().filter(|line| line.starts_with("BENCH")) {
        println!("{line}");
    }
}

/// A primary group and an optional second window sharing one backend.
pub(crate) struct Terminal {
    pub(crate) backend: Entity<Backend>,
    pub(in crate::shell) shell: Entity<Shell>,
    pub(crate) window: WindowHandle<Root>,
    pub(in crate::shell) peer: Option<(Entity<Shell>, WindowHandle<Root>)>,
    /// Dropped last: it checks that no entity outlives it.
    pub(crate) cx: TestAppContext,
}

/// Register the group only after its Shell has finished constructing the dock.
fn open_group(
    cx: &mut TestAppContext,
    backend: &Entity<Backend>,
    group: &str,
    [w, h]: [f32; 2],
    focus: Option<(CoreId, String)>,
) -> (Entity<Shell>, WindowHandle<Root>) {
    let mut shell = None;
    let window = cx.open_window(size(px(w), px(h)), |window, cx| {
        let theme = ChartTheme::default();
        let view =
            cx.new(|cx| Shell::new(backend.clone(), group.into(), focus, 0., theme, window, cx));
        shell = Some(view.clone());
        Root::new(view, window, cx)
    });
    backend.update(cx, |b, cx| {
        b.group_windows.insert(group.into(), window);
        cx.notify();
    });
    (shell.expect("shell"), window)
}

impl Terminal {
    /// Use the same theme and presentation scale for every dock measurement.
    pub(crate) fn app() -> TestAppContext {
        crate::test_locale::warm();
        let cx = TestAppContext::single();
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
        cx
    }

    /// Start with the caller's profile, window size and initial chart.
    pub(crate) fn open(
        mut cx: TestAppContext,
        backend: Entity<Backend>,
        group: &str,
        extent: [f32; 2],
        focus: Option<(CoreId, String)>,
    ) -> Self {
        cx.update(|app| dock_persist::register_panels(app, backend.clone(), 0.));
        let (shell, window) = open_group(&mut cx, &backend, group, extent, focus);
        cx.update(|app| detached::respawn_all(&backend, app));
        let mut terminal = Self {
            cx,
            backend,
            shell,
            window,
            peer: None,
        };
        terminal.settle();
        terminal
    }

    /// Keep a second group open through every subsequent transition.
    pub(crate) fn open_peer(&mut self, group: &str, extent: [f32; 2]) {
        self.peer = Some(open_group(&mut self.cx, &self.backend, group, extent, None));
        self.settle();
    }

    /// Deliver every deferred step and the frame that measures the dock.
    pub(crate) fn settle(&mut self) {
        for _ in 0..3 {
            // Restored panel windows open one per timer step.
            self.cx
                .executor()
                .advance_clock(std::time::Duration::from_millis(5));
            self.cx.run_until_parked();
            for handle in [Some(self.window), self.peer.as_ref().map(|p| p.1)]
                .into_iter()
                .flatten()
            {
                let mut visual = VisualTestContext::from_window(handle.into(), &self.cx);
                visual.update(|window, _| window.refresh());
                visual.simulate_frame();
            }
        }
        self.cx.run_until_parked();
    }

    /// Inspect a settled window without advancing the clock or forcing another draw.
    pub(in crate::shell) fn with_shell<R>(
        &mut self,
        inspect: impl FnOnce(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        self.window
            .update(&mut self.cx, |_, window, app| {
                self.shell
                    .update(app, |shell, cx| inspect(shell, window, cx))
            })
            .expect("group window")
    }

    /// Deliver the frames queued by an action before its result is inspected.
    pub(in crate::shell) fn act<R>(
        &mut self,
        act: impl FnOnce(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        let result = self.with_shell(act);
        self.settle();
        result
    }

    /// Reveal a covered row through the native tab selection without rebuilding the dock.
    pub(crate) fn activate_panel(&mut self, name: &str) -> bool {
        self.act(|shell, window, cx| {
            shell
                .dock
                .update(cx, |dock, cx| dock.activate_panel_by_name(name, window, cx))
        })
    }

    /// Choose a preset in the picker.
    pub(crate) fn choose(&mut self, id: &PresetId) {
        assert!(self.act(|shell, window, cx| {
            let mode = shell.applied_workspace_mode.into();
            shell.switch_preset(mode, id, window, cx)
        }));
    }
}
