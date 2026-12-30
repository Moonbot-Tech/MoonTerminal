//! Runtime appearance of a workspace and its detached windows. Tools use the app theme.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use gpui::{AnyWindowHandle, App, Context, Entity, WeakEntity, Window};
use moon_core::config::presets::sections::look::LookSection;
use moon_core::config::{AppConfig, ChartTheme, OrdersStyleSet, UiThemeMode, WorkspaceMode};
use moon_ui::{MoonPalette, MoonTheme, MoonThemeConfig};

use crate::Backend;

mod press;
use press::Hold;

/// Identify the stable palette actually painted in a window, including a scoped
/// workspace theme. An experimental palette uses its corresponding light or dark side.
pub(crate) fn palette_mode(p: MoonPalette) -> UiThemeMode {
    moon_core::config::presets::sections::look::THEMES
        .into_iter()
        .find(|&mode| crate::settings::card_palette(mode) == p)
        .unwrap_or_else(|| {
            if p.is_light() {
                UiThemeMode::Light
            } else {
                UiThemeMode::Dark
            }
        })
}

/// Each unset part follows the application independently, including live Settings changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    theme: Option<UiThemeMode>,
    scale: Option<f32>,
}

impl Default for Look {
    /// A workspace without a stored choice follows both application settings.
    fn default() -> Self {
        Self::new(None, None)
    }
}

/// The chosen values survive a window rebuild. Only an in-flight press delays their application.
#[derive(Default)]
pub(crate) struct WorkspaceLooks {
    /// Replace or clear entries here and notify the backend. The press survives a preset switch.
    pub(crate) modes: HashMap<WorkspaceMode, Look>,
    pub(crate) hold: Rc<Hold>,
}

impl WorkspaceLooks {
    /// Dropping an override must not detach the press owner shared by open hosts.
    pub(crate) fn set(&mut self, mode: WorkspaceMode, look: Look) {
        if look == Look::default() {
            self.modes.remove(&mode);
        } else {
            self.modes.insert(mode, look);
        }
    }
}

impl From<LookSection> for Look {
    /// Only the windowing layer deals in zoom factors instead of portable percentages.
    fn from(section: LookSection) -> Self {
        Self::new(section.theme(), section.scale().map(|p| p as f32 / 100.))
    }
}

impl From<Look> for LookSection {
    /// Save the requested choices, never the resolved application values.
    fn from(look: Look) -> Self {
        Self::new(look.theme, look.scale.map(|z| (z * 100.).round() as u16))
    }
}

/// Read the application directly when opening a tool from a themed window.
pub(crate) fn common_zoom(cx: &App) -> f32 {
    cx.try_global::<MoonTheme>()
        .map_or(1., |theme| theme.scale.zoom)
}

impl Look {
    /// Only repaired values may enter the mode table. Keep an unset scale distinct from 100%.
    pub(crate) fn new(theme: Option<UiThemeMode>, scale: Option<f32>) -> Self {
        Self {
            theme,
            scale: scale.map(moon_core::config::repair_ui_scale),
        }
    }

    /// A first-open size belongs to the destination even when restoration runs outside a window.
    pub(crate) fn zoom(self, cx: &App) -> f32 {
        self.scale.unwrap_or_else(|| common_zoom(cx))
    }

    /// The common toolbar keeps its existing contraction even at an identical numeric zoom.
    pub(crate) fn owns_scale(self) -> bool {
        self.scale.is_some()
    }

    /// Keep a true app follower free of overrides. A scale-only choice keeps the app's full palette.
    fn config(self, cx: &App) -> Option<MoonThemeConfig> {
        if let Some(theme) = self.theme {
            return Some(crate::startup::moon_theme_config_for_presentation(
                theme,
                self.zoom(cx),
            ));
        }
        self.scale.map(|scale| {
            cx.try_global::<MoonTheme>()
                .map(|theme| theme.config.clone())
                .unwrap_or_default()
                .with_zoom(scale)
        })
    }

    /// Panels which have always used saved chart colours keep ignoring a Settings draft.
    pub(crate) fn saved_chart_theme(self, config: &AppConfig) -> &ChartTheme {
        config.chart_theme_for(self.theme.unwrap_or(config.ui_theme_mode))
    }
}

/// A chart has three colour tables, while its order lines have two. Resolve both from one mode.
#[derive(Clone, Copy)]
pub(crate) struct ChartAppearance<'a> {
    source: &'a AppConfig,
    pub(crate) mode: UiThemeMode,
    pub(crate) look: Look,
}

impl<'a> ChartAppearance<'a> {
    /// The chart and its previews must agree even when Obsidian and Dark share a line style.
    pub(crate) fn chart_theme(self) -> &'a ChartTheme {
        self.source.chart_theme_for(self.mode)
    }

    /// Keep visual Settings drafts out of workspaces with their own theme.
    pub(crate) fn orders(self) -> &'a OrdersStyleSet {
        &self.source.orders
    }
}

impl Backend {
    /// The requested appearance for a group and mode, independent of which one is on screen.
    pub(crate) fn look_of(&self, group: &str, mode: WorkspaceMode) -> Look {
        self.window_looks
            .get(group)
            .and_then(|state| state.modes.get(&mode))
            .copied()
            .unwrap_or_default()
    }

    /// The charts, their observers and the native windows all use the same side of a held switch.
    pub(crate) fn workspace_look(&self, group: &str) -> Look {
        let Some(state) = self.window_looks.get(group) else {
            return Look::default();
        };
        let requested = if state.modes.is_empty() {
            Look::default()
        } else {
            self.look_of(group, self.workspace_mode(group))
        };
        state.hold.resolve(requested)
    }

    /// A draft is read only while painting its own scene. No draft enters the group table,
    /// detached hosts or a departing preset capture.
    pub(crate) fn scene_look(&self, group: &str, window: &Window) -> Look {
        self.host_look(group, Some(window.window_handle()))
    }

    /// Off-window chart observers retain the handle of the last real paint. A stack
    /// without a host yet uses the live group until its first frame identifies the owner.
    fn host_look(&self, group: &str, host: Option<AnyWindowHandle>) -> Look {
        if let Some(host) = host
            && crate::shell::editor::gate::is_edited(self, host)
            && self
                .group_windows
                .get(group)
                .is_none_or(|w| w.window_id() == host.window_id())
            && let Some((id, mode)) = self.presets.drafts.open.get(group)
            && let Some(item) = self.presets.drafts.get_in(id, *mode, group)
        {
            return crate::shell::editor::gate::preview_look(self, host, item.record.draft.look())
                .into();
        }
        self.workspace_look(group)
    }
}

impl Look {
    /// Marks and arrival frames are prepared outside their windows. The bundled modes are
    /// immutable. Parse each at most once on the UI thread, never once per chart per tick.
    pub(crate) fn palette(self, cx: &App) -> MoonPalette {
        thread_local! {
            static PALETTES: RefCell<HashMap<UiThemeMode, MoonPalette>> = RefCell::default();
        }
        match self.theme {
            Some(mode) => PALETTES.with_borrow_mut(|palettes| {
                *palettes.entry(mode).or_insert_with(|| {
                    MoonTheme::from_config(crate::startup::moon_theme_config_for_mode(mode)).palette
                })
            }),
            None => cx
                .try_global::<MoonTheme>()
                .map_or_else(MoonPalette::default, |theme| theme.palette),
        }
    }
}

impl Backend {
    /// Samples, depth plots and window creation read the same table as their live chart.
    pub(crate) fn workspace_chart_theme(&self, group: &str) -> &ChartTheme {
        self.chart_appearance(Some(group)).chart_theme()
    }

    /// Measure the popup's default accent against the target chart, including a live preview.
    pub(crate) fn workspace_ladder_highlight(&self, group: &str) -> [u8; 3] {
        crate::chartdx::ladder_highlight(self.workspace_chart_theme(group))
    }

    /// Resolve a chart at its owner, including calls made outside GPUI window updates.
    /// An unowned chart is a tool or a historical viewer and follows the common configuration.
    pub(crate) fn chart_appearance(&self, group: Option<&str>) -> ChartAppearance<'_> {
        self.appearance_at(group, None)
    }

    /// A reused live chart and a newly previewed one read the same drawing window.
    pub(crate) fn scene_appearance(
        &self,
        group: Option<&str>,
        window: &Window,
    ) -> ChartAppearance<'_> {
        self.appearance_at(group, Some(window.window_handle()))
    }

    /// The visible chart, its marks and the contrast of its border share a single owner.
    pub(crate) fn appearance_at(
        &self,
        group: Option<&str>,
        host: Option<AnyWindowHandle>,
    ) -> ChartAppearance<'_> {
        self.appearance_for(group.map(|g| self.host_look(g, host)).unwrap_or_default())
    }

    /// A chosen theme suppresses the Settings preview but keeps the saved colour table.
    fn appearance_for(&self, look: Look) -> ChartAppearance<'_> {
        let common = self.preview.as_ref().unwrap_or(&self.config);
        let source = if look.theme.is_some() {
            &self.config
        } else {
            common
        };
        ChartAppearance {
            source,
            mode: look.theme.unwrap_or(common.ui_theme_mode),
            look,
        }
    }

    /// Dialogs can be opened by a workspace chart, a detached host or a tool such as Screener.
    pub(crate) fn chart_appearance_in(&self, window: &Window) -> ChartAppearance<'_> {
        let id = window.window_handle().window_id();
        let group = self
            .group_windows
            .iter()
            .chain(
                self.detached_chart_windows
                    .iter()
                    .map(|(group, w)| (group, w)),
            )
            .find_map(|(group, w)| (w.window_id() == id).then_some(group.as_str()))
            .or_else(|| {
                self.detached_panel_windows
                    .iter()
                    .find_map(|((group, _), w)| (w.window_id() == id).then_some(group.as_str()))
            });
        self.scene_appearance(group, window)
    }
}

/// Only a changed workspace choice or an inherited part of a global write needs a new Moon config.
struct Binding {
    backend: WeakEntity<Backend>,
    group: String,
    installed: Cell<Option<Look>>,
    /// The editor can preview a scale before the corresponding live resize is allowed.
    native_scale: Cell<Option<f32>>,
}

impl Binding {
    /// Compare the small choice before constructing a config on the backend notification path.
    fn sync(&self, window: &mut Window, cx: &mut App, common_changed: bool) {
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        let look = backend.read(cx).scene_look(&self.group, window);
        let partial = look.theme.is_some() != look.scale.is_some();
        if self.installed.replace(Some(look)) != Some(look) || (common_changed && partial) {
            MoonTheme::set_window_config(window, look.config(cx), cx);
        }
        let b = backend.read(cx);
        if b.group_windows
            .get(&self.group)
            .is_some_and(|host| host.window_id() == window.window_handle().window_id())
        {
            let live = b.workspace_look(&self.group);
            if self.native_scale.replace(live.scale) != live.scale {
                crate::window::group_window::sync_minimum(live, window, cx);
            }
        }
    }
}

/// Bind before constructing children or seeding the root's clear colour. Workspace revisions
/// include mode changes that do not notify the whole backend. A global install only supplies
/// the missing half of a partial override, while MoonUI follows it directly for an empty look.
pub(crate) fn bind<T: 'static>(
    backend: &Entity<Backend>,
    group: &str,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    let hold = backend.update(cx, |b, _| {
        b.window_looks.entry(group.into()).or_default().hold.clone()
    });
    let binding = Rc::new(Binding {
        backend: backend.downgrade(),
        group: group.into(),
        installed: Cell::new(None),
        native_scale: Cell::new(None),
    });
    binding.sync(window, cx, false);
    let revision = backend.read(cx).workspace_revision();
    let on_choice = binding.clone();
    let on_mode = binding.clone();
    let observers = (
        window.observe(backend, cx, move |_, window, cx| {
            on_choice.sync(window, cx, false)
        }),
        window.observe(&revision, cx, move |_, window, cx| {
            on_mode.sync(window, cx, false)
        }),
        window.observe_global::<MoonTheme>(cx, move |window, cx| binding.sync(window, cx, true)),
    );
    let id = window.window_handle().window_id();
    let backend = backend.downgrade();
    cx.on_release(move |_, cx| {
        drop(observers);
        if hold.closed(id) {
            let _ = backend.update(cx, |_, cx| cx.notify());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests;
