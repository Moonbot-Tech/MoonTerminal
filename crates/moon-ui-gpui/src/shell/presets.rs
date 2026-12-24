//! Workspace preset transitions and the boundary between restore and user gestures.

mod fit;
mod migration;
pub(crate) mod sections;
mod slots;
pub(super) mod topology;

#[cfg(test)]
mod tests;

use std::rc::{Rc, Weak};

use gpui::{Context, Window};
use moon_core::config::WorkspaceMode;
use moon_core::config::presets::{
    CODECS, Preset, PresetId, PresetMode, PresetState, PresetTopology, Sections, codec,
};

pub(crate) use fit::DockFit;
pub(super) use migration::migrate_group;
pub(crate) use migration::{boot_state, seed_charts, seed_detached, seed_policies};
pub(crate) use topology::{auto_fingerprint, fingerprint};

use super::Shell;
use crate::presets::GLUES;

/// Guards expire with their owners, including on cancellation and window teardown.
#[derive(Default)]
pub(crate) struct OrderGuards(Vec<(Option<String>, Weak<()>)>);

impl OrderGuards {
    /// Keep a guard only for the lifetime of the actual drag or editor.
    pub(crate) fn hold(&mut self, group: Option<String>) -> Rc<()> {
        self.0.retain(|(_, token)| token.strong_count() != 0);
        let token = Rc::new(());
        self.0.push((group, Rc::downgrade(&token)));
        token
    }

    /// An editor without a group owns global authority.
    pub(crate) fn blocked(&self, group: &str) -> bool {
        self.0.iter().any(|(owner, token)| {
            owner.as_deref().is_none_or(|name| name == group) && token.strong_count() != 0
        })
    }
}

/// A saved copy can remain in the catalogue even when activation is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PresetRefusal {
    ReadOnly,
    MissingGroup,
    ModeChanged,
    OrderEdit,
}

/// How "Reset panel layout" ended in one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DockReset {
    Done,
    /// An order edit or a pending mode change holds the dock. Ask again.
    Later,
    /// This window has no preset with a layout.
    NoPreset,
}

/// A synchronous lease of the initiating Shell and its window.
pub(crate) struct PresetCx<'a, 'app> {
    shell: &'a mut Shell,
    group: String,
    window: &'a mut Window,
    app: &'a mut Context<'app, Shell>,
    /// Capture the final dock synchronously only when a Classic topology was installed.
    manual_applied: bool,
    auto_applied: bool,
    /// Only a personal preset may restore its group's original Lite inheritance.
    inherit_lite: bool,
    /// Only a saved preset may level the settings of the chart tabs beside Main.
    keep_tabs: bool,
    skipped: Vec<String>,
}

/// Read the definition itself, since remembered captures can predate panel options.
pub(super) fn definition<'a>(
    state: &'a PresetState,
    mode: PresetMode,
    id: &PresetId,
) -> Option<&'a Preset> {
    crate::presets::builtin::find(mode, id)
        .or_else(|| state.users.iter().find(|p| p.mode == mode && &p.id == id))
}

/// Codec defaults are used until a shipped file or personal baseline supplies the section.
pub(super) fn factory(mode: PresetMode, id: &PresetId) -> Sections {
    if let Some(definition) = crate::presets::builtin::find(mode, id) {
        return definition.sections.clone();
    }
    CODECS
        .iter()
        .filter(|section| section.modes().contains(&mode))
        .map(|section| (section.key().into(), section.factory(mode)))
        .collect()
}

/// The Manual layout this group's preset was last remembered with, or its definition.
fn manual_reference(state: &PresetState, group: &str) -> Option<PresetTopology> {
    let mode = PresetMode::Manual;
    let id = state.active(group, mode);
    let mut sections = state.resolved(group, &id, |id| factory(mode, id));
    serde_json::from_value(sections.remove("manual_dock")?).ok()
}

/// Remember the dock just before a panel leaves it for a window of its own. Every later capture
/// reads the panel's slot from here, after a restart too.
pub(super) fn remember_dock(state: &mut PresetState, group: &str, dock: serde_json::Value) {
    let id = state.active(group, PresetMode::Manual);
    state.remember(group, &id, Sections::from([("manual_dock".into(), dock)]));
}

/// Record the book style picked in the panel's own window as an edit of the active preset, as
/// the same pick in the dock is. Returns whether anything changed.
pub(crate) fn remember_book(
    state: &mut PresetState,
    group: &str,
    kind: Option<moon_core::config::BookKind>,
) -> bool {
    let Some(mut tree) = manual_reference(state, group) else {
        return false;
    };
    if tree.exchange_books == kind || !tree.panel_names().iter().any(|n| n == "ExchangeBooks") {
        return false;
    }
    tree.exchange_books = kind;
    remember_dock(state, group, serde_json::json!(tree));
    true
}

/// Drop the edits of the active preset's layout and return the layout itself, `None` when the
/// preset does not describe one.
pub(super) fn reset_dock(
    state: &mut PresetState,
    group: &str,
    mode: PresetMode,
) -> Option<Sections> {
    let key = match mode {
        PresetMode::Manual => "manual_dock",
        PresetMode::Auto => "auto_dock",
    };
    let id = state.active(group, mode);
    let value = state.section_default(group, &id, key, |id| factory(mode, id))?;
    let tree = serde_json::from_value::<PresetTopology>(value.clone()).ok()?;
    if tree.panel_names().is_empty() {
        return None;
    }
    state.forget_section(group, &id, key);
    Some(Sections::from([(key.into(), value)]))
}

/// A mode flip already exchanges the two retained dock layouts.
fn included(key: &str, mode: PresetMode, with_dock: bool) -> bool {
    codec(key).is_some_and(|c| c.modes().contains(&mode))
        && (with_dock || !matches!(key, "mode" | "manual_dock" | "auto_dock"))
}

impl PresetCx<'_, '_> {
    /// Before first layout the viewport is the only measured extent.
    fn extent(&self) -> topology::Extent {
        let mut size = self.shell.dock_extent.get();
        if size.width <= gpui::px(0.) || size.height <= gpui::px(0.) {
            size = self.window.viewport_size();
        }
        [size.width.into(), size.height.into()]
    }

    /// Use the same ownership projection for capture, installation and the picker.
    fn detached(&self) -> Vec<String> {
        self.shell.preset_detached(self.app)
    }

    /// Both workspace modes save the live dock with its active tabs and preset-only options.
    fn capture_live_dock(&self, mode: PresetMode) -> Option<serde_json::Value> {
        let backend = self.shell.backend.read(self.app);
        let fit = match mode {
            PresetMode::Manual => backend.manual_fits.get(&self.group),
            PresetMode::Auto => Some(&self.shell.auto_fit),
        };
        Self::capture_dock(
            self.shell.dock.read(self.app).dump(self.app),
            fit,
            self.extent(),
            &backend.presets,
            &self.group,
            mode,
            &self.detached(),
        )
    }

    /// Restore the preferred bases before converting the live dump to portable sizes.
    /// A Manual panel in its own window keeps the slot it was detached from.
    pub(in crate::shell) fn capture_dock(
        mut dump: moon_ui::DockAreaState,
        fit: Option<&DockFit>,
        extent: topology::Extent,
        state: &PresetState,
        group: &str,
        mode: PresetMode,
        detached: &[String],
    ) -> Option<serde_json::Value> {
        if let Some(fit) = fit {
            fit.restore(&mut dump);
        }
        let mut tree = topology::snapshot(&dump, extent, state, group, mode, detached, fit);
        if mode == PresetMode::Manual
            && !detached.is_empty()
            && let Some(reference) = manual_reference(state, group)
        {
            tree = slots::keep(tree, reference, detached, extent);
        }
        serde_json::to_value(tree).ok()
    }

    /// Capture the departing mode before any layout changes.
    fn capture(&mut self, mode: PresetMode, with_dock: bool) -> Sections {
        GLUES
            .iter()
            .filter(|g| included(g.key(), mode, with_dock))
            .filter_map(|g| g.capture(self).map(|value| (g.key().to_owned(), value)))
            .collect()
    }

    /// Apply known sections in registry order and aggregate unavailable names.
    fn apply(&mut self, mode: PresetMode, id: &PresetId, sections: &Sections, with_dock: bool) {
        self.inherit_lite =
            sections::lite::inherits(&self.shell.backend.read(self.app).presets, &self.group, id);
        let users = &self.shell.backend.read(self.app).presets.users;
        self.keep_tabs = !users.iter().any(|preset| &preset.id == id);
        for glue in GLUES {
            let key = glue.key();
            if included(key, mode, with_dock)
                && let Some(value) = sections.get(key)
                && codec(key).is_some_and(|c| c.validate(value, mode).is_ok())
            {
                let report = glue.apply(value, self);
                self.skipped.extend(report.skipped);
            }
        }
    }

    /// Only explicit topology edits may unlock an unreadable Auto file.
    /// A recovered shared selection also updates each Auto group's local sections.
    fn restore_selection(
        &mut self,
        state: &mut PresetState,
        mode: PresetMode,
        with_dock: bool,
        pending_auto: bool,
    ) {
        let backend = self.shell.backend.read(self.app);
        let id = state.active(&self.group, mode);
        let others = if pending_auto {
            other_auto_groups(state, &self.group, |g| backend.workspace_mode(g))
        } else {
            Vec::new()
        };
        let sections = restored_sections(
            state,
            &self.group,
            mode,
            with_dock,
            backend.auto_dock_automatic_persistence_allowed,
        );
        self.apply(mode, &id, &sections, true);
        self.apply_auto_groups(state, &id, others);
    }

    /// Auto dock events carry geometry and tab focus only. Restore local controls separately.
    fn apply_auto_groups(&mut self, state: &mut PresetState, id: &PresetId, others: Vec<String>) {
        let mode = PresetMode::Auto;
        let group = self.group.clone();
        for other in others {
            self.group.clone_from(&other);
            let destination = state.resolved(&other, id, |id| factory(mode, id));
            state.group_mut(&other).pending_auto_add =
                sections::chart_tabs::strip(&self.shell.backend, &other, self.app).is_none()
                    && sections::chart_tabs::requests_add(&destination);
            self.apply(mode, id, &destination, false);
        }
        self.group = group;
    }

    /// Refresh only shared fields. Other windows keep their local order and controls.
    /// The Auto dock adapter already publishes the topology to all Auto windows.
    fn refresh_shared(
        &mut self,
        mode: PresetMode,
        id: &PresetId,
        state: &PresetState,
        sections: &Sections,
    ) {
        let shared = shared_fields(sections);
        if shared.is_empty() {
            return;
        }
        let group = self.group.clone();
        let backend = self.shell.backend.read(self.app);
        let others = backend
            .group_windows
            .keys()
            .filter(|other| {
                **other != group
                    && PresetMode::from(backend.workspace_mode(other)) == mode
                    && state.active(other, mode) == *id
            })
            .cloned()
            .collect::<Vec<_>>();
        for other in others {
            self.group = other;
            self.apply(mode, id, &shared, false);
        }
        self.group = group;
    }

    /// Publish the final Classic dump and selection together, ahead of queued dock events.
    fn publish(&mut self, state: PresetState) {
        self.publish_with_filters(state, None);
    }

    /// Only a validated undo can restore a report preference alongside the layout.
    fn publish_with_filters(&mut self, mut state: PresetState, undo_open: Option<bool>) {
        let dock = self
            .manual_applied
            .then(|| self.shell.dock.read(self.app).dump(self.app));
        self.shell.backend.update(self.app, |b, app| {
            if let Some(dock) = dock {
                b.store_classic_dock_state(self.shell.group.clone(), dock);
                if let Some(stored) = b.dock_states.get_mut(&self.shell.group) {
                    let entry = state.group_mut(&self.shell.group);
                    entry.applied_manual = Some(fingerprint(&stored.dock));
                    entry.skip_manual_capture = false;
                    let visible = topology::raw(&stored.dock, [1.; 2]).panel_names();
                    stored.hidden.retain(|name, _| !visible.contains(name));
                    for panel in &self.shell.preset_hidden {
                        let dump = panel.dump(app);
                        stored.hidden.insert(dump.panel_name.clone(), dump);
                    }
                }
            }
            if self.auto_applied {
                state.applied_auto = b.auto_dock_topology().map(auto_fingerprint);
                state.skip_auto_capture = false;
            }
            state.invalidate_rows();
            let switched = state.active_auto != b.presets.active_auto;
            let reset_filter = crate::panels::ReportPanel::apply_preset_filters(
                &mut b.layout,
                &b.presets,
                &mut state,
                undo_open,
            );
            b.layout_dirty |= reset_filter;
            b.presets = state;
            if switched || reset_filter {
                b.report_revision.update(app, |_, cx| cx.notify());
            }
            b.presets_dirty = b.presets_writable;
            b.preset_switch_pending = b.presets_writable;
            // Wake sibling windows even when no market tick or Lite change follows a deletion.
            app.notify();
        });
        // Auto siblings can encounter the same unknown tab on one switch.
        let skipped = &mut self.skipped;
        if !skipped.is_empty() {
            skipped.sort();
            skipped.dedup();
            let text = rust_i18n::t!("presets.skipped", names = skipped.join(", ")).to_string();
            self.shell.picker_notice(text, self.app);
        }
        self.app.notify();
    }
}

/// Project the profile-owned fields without replaying another group's local edit.
fn shared_fields(sections: &Sections) -> Sections {
    sections
        .iter()
        .filter_map(|(key, value)| {
            codec(key)?
                .split_shared(&mut value.clone())
                .map(|v| (key.clone(), v))
        })
        .collect()
}

/// Include closed Auto groups so they never reopen on the previous preset's local settings.
fn other_auto_groups(
    state: &PresetState,
    group: &str,
    mode: impl Fn(&str) -> WorkspaceMode,
) -> Vec<String> {
    state
        .groups
        .keys()
        .filter(|g| g.as_str() != group && mode(g) == WorkspaceMode::AutoTrading)
        .cloned()
        .collect()
}

/// Resolve only the sections an automatic visit owns. Keep protected shared
/// geometry away from the user-edit setter even while applying local chart options.
fn restored_sections(
    state: &PresetState,
    group: &str,
    mode: PresetMode,
    with_dock: bool,
    auto_writable: bool,
) -> Sections {
    let id = state.active(group, mode);
    let mut sections = state.resolved(group, &id, |id| factory(mode, id));
    sections
        .retain(|key, _| included(key, mode, with_dock) && (key != "auto_dock" || auto_writable));
    sections
}

/// Include pending and suspended windows, but let a live Classic dock defeat a stale spec.
fn detached_names<'a>(
    group: &str,
    docked: &[String],
    saved: &[crate::window::detached::DetachedSpec],
    live: impl Iterator<Item = &'a (String, String)>,
) -> Vec<String> {
    let mut names: Vec<_> = live
        .filter(|(owner, _)| owner == group)
        .map(|(_, name)| name.clone())
        .collect();
    for spec in saved {
        if spec.group == group && !docked.contains(&spec.panel) && !names.contains(&spec.panel) {
            names.push(spec.panel.clone());
        }
    }
    names
}

impl Shell {
    /// Auto hosts temporary instances of detached Classic panels.
    pub(super) fn preset_detached(&self, cx: &gpui::App) -> Vec<String> {
        if self.applied_workspace_mode == WorkspaceMode::AutoTrading {
            return Vec::new();
        }
        let b = self.backend.read(cx);
        detached_names(
            &self.group,
            &self.dock.read(cx).topology_by_name(cx).panel_names(),
            &b.detached,
            b.detached_panel_windows.keys(),
        )
    }

    /// Rendering a disabled picker must not acquire an order guard or log every frame.
    pub(super) fn preset_blocked(&self, mode: PresetMode, cx: &gpui::App) -> bool {
        let b = self.backend.read(cx);
        b.preset_guards.blocked(&self.group)
            || (mode == PresetMode::Auto
                && b.group_windows.keys().any(|g| {
                    b.workspace_mode(g) == WorkspaceMode::AutoTrading && b.preset_guards.blocked(g)
                }))
    }

    /// Prepare a guarded gesture, including every live Auto group sharing the changed layout.
    fn preset_context<'a, 'app>(
        &'a mut self,
        mode: PresetMode,
        window: &'a mut Window,
        cx: &'a mut Context<'app, Self>,
    ) -> Result<PresetCx<'a, 'app>, PresetRefusal> {
        let b = self.backend.read(cx);
        if !b.presets_writable {
            return Err(PresetRefusal::ReadOnly);
        }
        if !b.presets.groups.contains_key(&self.group) {
            return Err(PresetRefusal::MissingGroup);
        }
        if PresetMode::from(self.applied_workspace_mode) != mode
            || b.workspace_mode(&self.group) != self.applied_workspace_mode
        {
            return Err(PresetRefusal::ModeChanged);
        }
        if self.preset_blocked(mode, cx) {
            return Err(PresetRefusal::OrderEdit);
        }
        Ok(self.lease(mode, window, cx))
    }

    /// Open the adapters over this window once its personal layout has the dock's coordinates.
    fn lease<'a, 'app>(
        &'a mut self,
        mode: PresetMode,
        window: &'a mut Window,
        cx: &'a mut Context<'app, Self>,
    ) -> PresetCx<'a, 'app> {
        let host = self.dock_extent.get();
        if host.width > gpui::px(0.) && host.height > gpui::px(0.) {
            self.backend.update(cx, |b, _| {
                b.presets_dirty |= migration::measure_personal(
                    &mut b.presets,
                    &self.group,
                    mode,
                    [host.width.into(), host.height.into()],
                );
            });
        }
        PresetCx {
            group: self.group.clone(),
            shell: self,
            window,
            app: cx,
            manual_applied: false,
            auto_applied: false,
            inherit_lite: false,
            keep_tabs: false,
            skipped: Vec::new(),
        }
    }

    /// Whether this window's MANUAL layout belongs to a preset that may be written.
    fn manual_preset(&self, cx: &gpui::App) -> bool {
        let b = self.backend.read(cx);
        self.applied_workspace_mode == WorkspaceMode::Classic
            && b.presets_writable
            && b.presets.groups.contains_key(&self.group)
    }

    /// Record the dock while the panel about to be detached still stands in it.
    pub(super) fn remember_before_detach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.manual_preset(cx) {
            return;
        }
        let mode = PresetMode::Manual;
        let Some(dock) = self.lease(mode, window, cx).capture_live_dock(mode) else {
            return;
        };
        self.backend.update(cx, |b, _| {
            remember_dock(&mut b.presets, &self.group, dock);
            b.presets_dirty = true;
        });
    }

    /// Return a detached panel to its slot in the active preset.
    ///
    /// Returns:
    ///     `false`, leaving the dock alone, when the preset has no place for the panel.
    pub(super) fn redock_in_preset(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.manual_preset(cx) {
            return false;
        }
        let mode = PresetMode::Manual;
        let detached = self.preset_detached(cx);
        let ctx = self.lease(mode, window, cx);
        let extent = ctx.extent();
        let Some(tree) = ctx
            .capture_live_dock(mode)
            .and_then(|dock| serde_json::from_value::<PresetTopology>(dock).ok())
            .filter(|tree| tree.panel_names().iter().any(|own| own == name))
        else {
            return false;
        };
        let group = self.group.clone();
        let Some(panel) =
            crate::window::detached::build_panel(name, &group, &self.backend, window, cx)
        else {
            return false;
        };
        let before = self.backend.read(cx).manual_fits.get(&group).cloned();
        let book = tree.clone();
        let hidden = &mut self.preset_hidden;
        let fit = self.dock.update(cx, |dock, app| {
            sections::manual_dock::redock(
                dock,
                app,
                window,
                tree,
                panel,
                &detached,
                extent,
                hidden,
                &before.unwrap_or_default(),
                |name| crate::persistence::dock_persist::panel_state_with_group(name, &group),
            )
        });
        let Some(fit) = fit else { return false };
        // The window may carry the style of the preset it was detached under.
        if name == "ExchangeBooks"
            && let Some(style) = self.backend.read(cx).preset_books.get(&group)
            && let Some(style) = style.upgrade()
        {
            sections::manual_dock::apply_book(&book, &style, cx);
        }
        self.backend.update(cx, |b, _| {
            b.manual_fits.insert(group, fit);
        });
        true
    }

    /// Install the layout of the active preset and forget its edits, leaving the preset's other
    /// settings as they are.
    pub(super) fn reset_preset_dock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DockReset {
        let mode = self.applied_workspace_mode.into();
        let mut ctx = match self.preset_context(mode, window, cx) {
            Ok(ctx) => ctx,
            Err(PresetRefusal::ModeChanged | PresetRefusal::OrderEdit) => return DockReset::Later,
            Err(PresetRefusal::ReadOnly | PresetRefusal::MissingGroup) => {
                return DockReset::NoPreset;
            }
        };
        let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
        let Some(sections) = reset_dock(&mut state, &ctx.group, mode) else {
            return DockReset::NoPreset;
        };
        let id = state.active(&ctx.group, mode);
        ctx.apply(mode, &id, &sections, true);
        ctx.publish(state);
        DockReset::Done
    }

    /// Capture a single coherent view for the picker, save-as or export.
    pub(super) fn preset_snapshot(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Sections> {
        let mode = self.applied_workspace_mode.into();
        self.preset_context(mode, window, cx)
            .ok()
            .map(|mut ctx| ctx.capture(mode, true))
    }

    /// Activate a copy without replaying its representative chart settings onto live stacks.
    pub(super) fn adopt_copy(
        &mut self,
        mode: PresetMode,
        id: &PresetId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), PresetRefusal> {
        let mut ctx = self.preset_context(mode, window, cx)?;
        let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
        let group = ctx.group.clone();
        let leaving = state.active(&group, mode);
        if mode == PresetMode::Auto {
            let b = ctx.shell.backend.read(ctx.app);
            for other in other_auto_groups(&state, &group, |g| b.workspace_mode(g)) {
                if state.pending_first_apply.contains(&other) {
                    continue;
                }
                ctx.group = other;
                let local = ctx.capture(mode, false);
                state.remember(&ctx.group, &leaving, local.clone());
                state.remember(&ctx.group, id, local);
            }
            ctx.group.clone_from(&group);
        }
        state.switch_plan(&group, mode, id, ctx.capture(mode, true), |_| {
            Sections::new()
        });
        ctx.publish(state);
        Ok(())
    }

    /// Capture local edits, switch the active selection and restore the target view.
    pub(crate) fn switch_preset(
        &mut self,
        mode: PresetMode,
        id: &PresetId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.transition(mode, id, false, window, cx).is_ok()
    }

    /// Plan in a private copy. A refused unlink never reaches an adapter or publishes a selection.
    pub(super) fn transition(
        &mut self,
        mode: PresetMode,
        id: &PresetId,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<
        Option<moon_core::config::presets::user::Removed>,
        moon_core::config::presets::PresetError,
    > {
        use moon_core::config::presets::PresetError;
        let mut ctx = self
            .preset_context(mode, window, cx)
            .map_err(|reason| PresetError::Malformed(format!("preset refused: {reason:?}")))?;
        let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
        let leaving = state.active(&ctx.group, mode);
        if leaving == *id {
            return Err(PresetError::Malformed("already selected".into()));
        }
        let group = ctx.group.clone();
        let others = if mode == PresetMode::Auto {
            let backend = ctx.shell.backend.read(ctx.app);
            other_auto_groups(&state, &group, |g| backend.workspace_mode(g))
        } else {
            Vec::new()
        };
        for other in &others {
            ctx.group.clone_from(other);
            if !state.pending_first_apply.contains(other) {
                state.remember(other, &leaving, ctx.capture(mode, false));
            }
        }
        ctx.group.clone_from(&group);
        let plan = state.switch_plan(&group, mode, id, ctx.capture(mode, true), |id| {
            factory(mode, id)
        });
        let removed = delete
            .then(|| state.remove_user(&moon_core::config::paths::user_presets_dir(), &leaving))
            .transpose()?;
        let appearing = crate::chrome::lite::hidden_mask(
            ctx.shell.backend.read(ctx.app).layout.lite_for(&group),
        );
        ctx.apply(mode, id, &plan.apply, true);
        if appearing != 0 && !ctx.shell.backend.read(ctx.app).lite_cfg(&group).on {
            crate::chrome::lite::start_reveal_mask(appearing, ctx.window.window_handle(), ctx.app);
        }
        if mode == PresetMode::Manual {
            state.group_mut(&group).pending_manual_apply = false;
        }
        ctx.apply_auto_groups(&mut state, id, others);
        ctx.publish(state);
        Ok(removed)
    }

    /// Capture unswitched changes before reset so undo includes the most recent drag.
    pub(crate) fn reset_preset(
        &mut self,
        mode: PresetMode,
        id: &PresetId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Ok(mut ctx) = self.preset_context(mode, window, cx) else {
            return false;
        };
        let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
        if state.active(&ctx.group, mode) != *id {
            return false;
        }
        let captured = ctx.capture(mode, true);
        state.remember(&ctx.group, id, captured);
        let sections = state.reset(&ctx.group, id, |id| factory(mode, id));
        ctx.apply(mode, id, &sections, true);
        ctx.refresh_shared(mode, id, &state, &sections);
        ctx.publish(state);
        true
    }

    /// A stale notification must never overwrite another group or a newer selection.
    pub(crate) fn undo_preset_reset(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mode = self.applied_workspace_mode.into();
        let Ok(mut ctx) = self.preset_context(mode, window, cx) else {
            return false;
        };
        let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
        let undo_open = state.undo.as_ref().and_then(|u| u.autopilot_show_open);
        let Some((group, id, _)) = state.undo_reset(generation) else {
            return false;
        };
        if ctx.group != group || state.active(&group, mode) != id {
            return false;
        }
        let sections = state.resolved(&group, &id, |id| factory(mode, id));
        ctx.apply(mode, &id, &sections, true);
        ctx.refresh_shared(mode, &id, &state, &sections);
        ctx.publish_with_filters(state, undo_open);
        true
    }

    /// Only reconciliation of a live mode change captures the leaving view.
    pub(super) fn flip_preset_mode(
        &mut self,
        next: WorkspaceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.read(cx);
        if !backend.presets_writable || !backend.presets.groups.contains_key(&self.group) {
            self.apply_workspace_mode(next, window, cx);
            return;
        }
        let previous = self.applied_workspace_mode.into();
        let group = self.group.clone();
        let mut state = self.backend.read(cx).presets.clone();
        if state.pending_first_apply.contains(&group) {
            // The deferred attempt owns first application. There is no departing view to save yet.
            self.apply_workspace_mode(next, window, cx);
            return;
        }
        let mut ctx = PresetCx {
            group: group.clone(),
            shell: self,
            window,
            app: cx,
            manual_applied: false,
            auto_applied: false,
            inherit_lite: false,
            keep_tabs: false,
            skipped: Vec::new(),
        };
        if state.undo.as_ref().is_some_and(|u| u.group == group) {
            state.undo = None;
        }
        let id = state.active(&group, previous);
        state.remember(&group, &id, ctx.capture(previous, false));
        let mode = next.into();
        let id = state.active(&group, mode);
        let first = id == moon_core::config::presets::mode_default(mode)
            && !state
                .groups
                .get(&group)
                .is_some_and(|entry| entry.memory.contains_key(&id));
        // Auto is shared. A second window must not reinstall the factory over the
        // live topology already established by another group's first visit.
        let pending_manual = mode == PresetMode::Manual
            && std::mem::take(&mut state.group_mut(&group).pending_manual_apply);
        let pending_auto =
            mode == PresetMode::Auto && std::mem::take(&mut state.pending_auto_apply);
        let with_dock = pending_auto
            || pending_manual
            || first
                && (mode == PresetMode::Manual
                    || (!state.auto_memory.contains_key(&id)
                        && state
                            .groups
                            .values()
                            .all(|entry| !entry.memory.contains_key(&id))
                        && ctx
                            .shell
                            .backend
                            .read(ctx.app)
                            .auto_dock_topology()
                            .is_none()));
        ctx.shell.apply_workspace_mode(next, ctx.window, ctx.app);
        ctx.restore_selection(&mut state, mode, with_dock, pending_auto);
        ctx.publish(state);
    }

    /// An ordinary restored Shell must never capture its transient Classic construction state.
    pub(super) fn defer_first_preset(&mut self, window: &Window, cx: &mut Context<Self>) {
        let state = &self.backend.read(cx).presets;
        let pending_manual = self.applied_workspace_mode == WorkspaceMode::Classic
            && state
                .groups
                .get(&self.group)
                .is_some_and(|g| g.pending_manual_apply);
        let pending_auto =
            self.applied_workspace_mode == WorkspaceMode::AutoTrading && state.pending_auto_apply;
        if self.first_preset_scheduled
            || !(pending_auto || pending_manual || state.pending_first_apply.contains(&self.group))
        {
            return;
        }
        self.first_preset_scheduled = true;
        let shell = cx.entity().downgrade();
        window.defer(cx, move |window, app| {
            let _ = shell.update(app, |shell, cx| {
                shell.first_preset_scheduled = false;
                let mode = shell.applied_workspace_mode.into();
                let Ok(mut ctx) = shell.preset_context(mode, window, cx) else {
                    // The next window reconciliation retries after the guard is released.
                    return;
                };
                let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
                let pending_manual = mode == PresetMode::Manual
                    && std::mem::take(&mut state.group_mut(&ctx.group).pending_manual_apply);
                let pending_auto =
                    mode == PresetMode::Auto && std::mem::take(&mut state.pending_auto_apply);
                if pending_manual
                    && let Some((_, live)) = &mut state.group_mut(&ctx.group).deleted_manual
                {
                    *live = Some(ctx.capture(mode, true));
                }
                if state.pending_first_apply.remove(&ctx.group) || pending_manual || pending_auto {
                    ctx.restore_selection(&mut state, mode, true, pending_auto);
                    ctx.publish(state);
                }
            });
        });
    }
}
