//! Workspace preset transitions and the boundary between restore and user gestures.

pub(super) mod bridge;
mod fit;
mod migration;
pub(crate) mod sections;
pub(super) mod slots;
pub(super) mod topology;
pub(crate) mod windows;

#[cfg(test)]
pub(crate) mod tests;

use std::rc::{Rc, Weak};

use gpui::{Context, Window};
use moon_core::config::WorkspaceMode;
use moon_core::config::presets::{
    CODECS, Preset, PresetId, PresetMode, PresetState, PresetTopology, Sections, codec,
};

pub(crate) use bridge::marked;
pub(crate) use fit::DockFit;
pub(crate) use migration::{boot_state, seed_charts, seed_detached, seed_policies};
pub(super) use migration::{migrate_group, stored_manual};
pub(crate) use slots::remember_book;
pub(crate) use topology::{auto_fingerprint, fingerprint};

use super::Shell;
use crate::presets::GLUES;

/// Each Auto host copies its own released bases without sharing pixel sizes.
pub(super) struct AutoDockCopied {
    pub(super) source: PresetId,
    pub(super) copy: PresetId,
}
impl gpui::EventEmitter<AutoDockCopied> for crate::Backend {}

/// Guards expire with their owners, including on cancellation and window teardown.
#[derive(Default)]
pub(crate) struct OrderGuards {
    edits: Vec<(Option<String>, Weak<()>)>,
    /// An acknowledged write can wait for an order edit, or lose its owner window.
    pub(super) deferred: Option<super::editor::session::PendingInstall>,
    pub(super) manual: std::collections::HashMap<String, super::editor::session::PendingInstall>,
}

impl OrderGuards {
    /// Keep a guard only for the lifetime of the actual drag or editor.
    pub(crate) fn hold(&mut self, group: Option<String>) -> Rc<()> {
        self.edits.retain(|(_, token)| token.strong_count() != 0);
        let token = Rc::new(());
        self.edits.push((group, Rc::downgrade(&token)));
        token
    }

    /// An editor without a group owns global authority.
    pub(crate) fn blocked(&self, group: &str) -> bool {
        self.edits.iter().any(|(owner, token)| {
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
    /// The outgoing mode can differ from the backend's newly selected mode.
    mode: PresetMode,
    shell: &'a mut Shell,
    group: String,
    window: &'a mut Window,
    app: &'a mut Context<'app, Shell>,
    /// Capture the final dock synchronously only when a Classic topology was installed.
    manual_applied: bool,
    auto_applied: bool,
    /// The incoming desktop can reserve a different set of panels from the outgoing one.
    destination_panels: Option<Vec<String>>,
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
    let mut tree = serde_json::from_value::<PresetTopology>(value.clone()).ok()?;
    if tree.engine.is_none() && tree.panel_names().is_empty() {
        return None;
    }
    state.forget_section(group, &id, key);
    let mut result = Sections::from([(key.into(), value)]);
    if let Some(set) = windows::effective(state, group, mode) {
        let names = set.panel_names().collect::<Vec<_>>();
        // A Settings reset owns only the primary dock. Preserve window overrides
        // and keep their panels out of subsequent captures and resize projections.
        if mode == PresetMode::Manual && tree.panel_names().iter().any(|name| names.contains(name))
        {
            tree.retain_panels(|name| !names.iter().any(|held| held == name));
            if tree.panel_names().is_empty() {
                tree.engine = Some(moon_core::config::presets::DockEngine::Editor);
            }
            result.insert(key.into(), serde_json::json!(tree));
            state.remember(group, &id, result.clone());
        }
        result.insert("windows".into(), serde_json::json!(set));
    }
    Some(result)
}

/// A mode flip already exchanges both retained dock layouts and their button panels.
fn included(key: &str, mode: PresetMode, with_dock: bool) -> bool {
    codec(key).is_some_and(|c| c.modes().contains(&mode))
        && (with_dock
            || !matches!(
                key,
                "mode"
                    | "manual_dock"
                    | "auto_dock"
                    | "auto_blocks"
                    | "bars"
                    | "auto_bars"
                    | "auto_look"
            ))
}

impl PresetCx<'_, '_> {
    /// Before first layout the viewport is the only measured extent.
    pub(super) fn extent(&self) -> topology::Extent {
        let mut size = self.shell.dock_extent.get();
        if size.width <= gpui::px(0.) || size.height <= gpui::px(0.) {
            size = self.window.viewport_size();
        }
        [size.width.into(), size.height.into()]
    }

    /// Use the same ownership projection for capture, installation and the picker.
    fn detached(&self) -> Vec<String> {
        self.destination_panels
            .clone()
            .unwrap_or_else(|| self.shell.preset_detached(self.app))
    }

    /// Both workspace modes save the live dock with its active tabs and preset-only options.
    fn capture_live_dock(&self, mode: PresetMode) -> Option<serde_json::Value> {
        let backend = self.shell.backend.read(self.app);
        if let Some((mut tree, _)) = self.shell.editor_snapshot(mode, self.extent(), self.app) {
            tree.rail_width = None;
            return serde_json::to_value(tree).ok();
        }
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
        let fit = fit.filter(|_| !bridge::marked(state, group, mode));
        if let Some(fit) = fit {
            fit.restore(&mut dump);
        }
        let mut tree = topology::snapshot(&dump, extent, state, group, mode, detached, fit);
        if mode == PresetMode::Manual
            && !detached.is_empty()
            && let Some(reference) = slots::manual_reference(state, group)
        {
            tree = slots::keep(tree, reference, detached, extent);
        }
        tree.engine = match mode {
            PresetMode::Manual => state.groups.get(group).and_then(|g| g.live_manual.engine),
            PresetMode::Auto => state.live_auto.engine,
        };
        serde_json::to_value(tree).ok()
    }

    /// Capture the departing mode before any layout changes.
    pub(super) fn capture(&mut self, mode: PresetMode, with_dock: bool) -> Sections {
        self.mode = mode;
        let mut values: Sections = GLUES
            .iter()
            .filter(|g| included(g.key(), mode, with_dock))
            .filter_map(|g| g.capture(self).map(|value| (g.key().to_owned(), value)))
            .collect();
        windows::active(
            self.shell.backend.read(self.app),
            &self.group,
            mode,
            &mut values,
        );
        values
    }

    /// An AUTO sibling contributes its own local controls but never a second shared dock.
    pub(super) fn capture_auto_group(&mut self, group: &str) -> Sections {
        let owner = std::mem::replace(&mut self.group, group.to_owned());
        let local = self.capture(PresetMode::Auto, false);
        self.group = owner;
        local
    }

    /// Apply all controls before bounding a selection. The Lite fallback may be narrower
    /// than the explicit rows in the same switch, or belong to the previous AUTO choice.
    /// Only the selection owner can clear an omitted look. A sibling receives just
    /// its own local controls, never the shared AUTO appearance or dock.
    pub(super) fn apply(
        &mut self,
        mode: PresetMode,
        id: &PresetId,
        fields: &Sections,
        with_dock: bool,
    ) {
        let key = moon_core::config::presets::sections::look::LookSection::key(mode);
        if with_dock && !fields.contains_key(key) {
            sections::look::install(self, mode, Default::default());
        }
        self.apply_sections(mode, id, fields, with_dock);
    }

    /// A dock reset or tab visit installs only the named sections. Leave all
    /// omitted fields alone, including any previously selected appearance.
    pub(super) fn apply_sections(
        &mut self,
        mode: PresetMode,
        id: &PresetId,
        sections: &Sections,
        with_dock: bool,
    ) {
        self.mode = mode;
        if with_dock {
            self.destination_panels = windows::destination(
                self.shell.backend.read(self.app),
                &self.group,
                mode,
                sections,
            );
        }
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
        self.shell.backend.update(self.app, |b, app| {
            crate::panels::instance::own::slots::incoming(b, &self.group, id, sections, app)
        });
        // Blocks follow the dock in the adapter order. The new group choices
        // are available only after both sections have been installed.
        if self.manual_applied && mode == PresetMode::Manual {
            let detached = self.detached();
            self.shell.manual_editor_applied(
                id,
                sections,
                &detached,
                self.extent(),
                self.window,
                self.app,
            );
        }
        self.destination_panels = None;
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
        let pending = if pending_auto {
            self.shell
                .backend
                .update(self.app, |b, _| b.preset_guards.deferred.take())
        } else if mode == PresetMode::Manual && with_dock {
            self.shell
                .backend
                .update(self.app, |b, _| b.preset_guards.manual.remove(&self.group))
        } else {
            None
        };
        if let Some(mut peers) = pending
            && peers.id == id
        {
            // The first window to reconcile may itself be one of the original peers.
            let mut active = others.clone();
            active.push(self.group.clone());
            peers.refresh_peer_sections(state, &active, self, true);
            let destination = state.resolved(&self.group, &id, |i| factory(mode, i));
            peers.refresh_legacy_tabs(state, &active, &destination, self.shell, self.app);
        }
        let sections = restored_sections(
            state,
            &self.group,
            mode,
            with_dock,
            self.shell
                .backend
                .read(self.app)
                .auto_dock_automatic_persistence_allowed,
        );
        self.apply(mode, &id, &sections, true);
        self.apply_auto_groups(state, &id, others);
    }

    /// Apply only the current marked dock, block and row links after a deletion elsewhere.
    /// A splitter drag or Lite edit can still be newer than the remembered preset.
    fn prune_dock(&mut self, state: &PresetState, mode: PresetMode) {
        let id = state.active(&self.group, mode);
        let mut sections: Sections = GLUES
            .iter()
            .filter(|glue| {
                matches!(
                    glue.key(),
                    "manual_dock" | "auto_dock" | "blocks" | "auto_blocks" | "bars" | "auto_bars"
                ) && included(glue.key(), mode, true)
            })
            .filter_map(|glue| glue.capture(self).map(|v| (glue.key().to_owned(), v)))
            .collect();
        if mode == PresetMode::Auto {
            self.shell
                .backend
                .update(self.app, |b, _| b.presets.prune_auto_overrides());
        }
        state.library.prune(&mut sections);
        self.apply_sections(mode, &id, &sections, true);
    }

    /// Auto dock events carry geometry and tab focus only. Restore local controls separately.
    pub(super) fn apply_auto_groups(
        &mut self,
        state: &mut PresetState,
        id: &PresetId,
        others: Vec<String>,
    ) {
        let mode = PresetMode::Auto;
        let group = self.group.clone();
        for other in others {
            self.group.clone_from(&other);
            let destination = state.resolved(&other, id, |id| factory(mode, id));
            state.group_mut(&other).pending_auto_add = self
                .shell
                .backend
                .read(self.app)
                .preset_charts
                .get(&other)
                .and_then(|hosts| hosts.named(crate::persistence::chart_persist::FIRST_HOST))
                .is_none()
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

    /// Validate the old desktop on the private selection before mutating controls,
    /// deleting a definition or lending any live charts.
    fn stage_windows(&mut self, state: &mut PresetState) -> bool {
        if let Err(error) =
            windows::retain_desktop(self.shell.backend.read(self.app), state, self.app)
        {
            log::warn!("cannot capture detached windows: {error:#}");
            self.shell.editor_problem(None, self.app);
            return false;
        }
        true
    }

    /// Publish the final Classic dump and selection together, ahead of queued dock events.
    pub(super) fn publish(&mut self, state: PresetState) {
        self.publish_with_filters(state, None);
    }

    /// Only a validated undo can restore a report preference alongside the layout.
    fn publish_with_filters(&mut self, mut state: PresetState, undo_open: Option<bool>) {
        let dock = self
            .manual_applied
            .then(|| self.shell.dock.read(self.app).dump(self.app));
        self.shell.backend.update(self.app, |b, app| {
            crate::problem_report::work::remember_settings(b, app);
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
            // The plan predates the adapters' writes to the live journal records.
            state.live_auto = std::mem::take(&mut b.presets.live_auto);
            for (name, group) in &mut state.groups {
                if let Some(live) = b.presets.groups.get_mut(name) {
                    // Definition deletion and undo edit the journal on the selection copy.
                    // Only the live block adapters write to the outgoing backend during apply.
                    live.live_manual.window_session = group.live_manual.window_session.take();
                    live.live_auto.window_session = group.live_auto.window_session.take();
                    group.live_manual = std::mem::take(&mut live.live_manual);
                    group.live_auto = std::mem::take(&mut live.live_auto);
                }
            }
            state.refresh_removed_blocks();
            b.presets = state;
            windows::publish(b, &self.group, app);
            if !b.presets.pending_auto_apply {
                b.preset_guards.deferred = None;
            }
            b.preset_guards.manual.retain(|group, pending| {
                b.presets.groups.get(group).is_some_and(|entry| {
                    entry.pending_manual_apply && entry.active_manual == pending.id
                })
            });
            // Reset and Undo can replace the shared AUTO dock without applying any
            // sections to its peers. Only the published state resolves their new slots.
            crate::panels::instance::own::slots::republish(b, app);
            crate::problem_report::work::remember_settings(b, app);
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
pub(super) fn other_auto_groups(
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
    sections.retain(|key, _| {
        included(key, mode, with_dock || key == "auto_look")
            && (key != "auto_dock" || auto_writable)
    });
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
            return windows::session(
                &self.backend.read(cx).presets,
                &self.group,
                PresetMode::Auto,
            )
            .into_iter()
            .flat_map(|s| &s.open)
            .filter_map(|item| item.slot.as_ref().map(|slot| slot.panel.clone()))
            .collect();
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

    /// Validate at click time and again before committing, without acquiring any mutable state.
    pub(super) fn preset_refusal(&self, mode: PresetMode, cx: &gpui::App) -> Option<PresetRefusal> {
        let b = self.backend.read(cx);
        if !b.presets_writable {
            Some(PresetRefusal::ReadOnly)
        } else if !b.presets.groups.contains_key(&self.group) {
            Some(PresetRefusal::MissingGroup)
        } else if PresetMode::from(self.applied_workspace_mode) != mode
            || b.workspace_mode(&self.group) != self.applied_workspace_mode
        {
            Some(PresetRefusal::ModeChanged)
        } else if self.preset_blocked(mode, cx) {
            Some(PresetRefusal::OrderEdit)
        } else {
            None
        }
    }

    /// Prepare a guarded gesture, including every live Auto group sharing the changed layout.
    fn preset_context<'a, 'app>(
        &'a mut self,
        mode: PresetMode,
        window: &'a mut Window,
        cx: &'a mut Context<'app, Self>,
    ) -> Result<PresetCx<'a, 'app>, PresetRefusal> {
        if let Some(reason) = self.preset_refusal(mode, cx) {
            return Err(reason);
        }
        Ok(self.lease(mode, window, cx))
    }

    /// Open the adapters over this window once its personal layout has the dock's coordinates.
    pub(super) fn lease<'a, 'app>(
        &'a mut self,
        mode: PresetMode,
        window: &'a mut Window,
        cx: &'a mut Context<'app, Self>,
    ) -> PresetCx<'a, 'app> {
        self.backend.update(cx, windows::flush_moves);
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
        self.unmeasured_lease(mode, window, cx)
    }

    /// Opening a draft must not migrate or dirty a personal baseline, even before first layout.
    pub(super) fn unmeasured_lease<'a, 'app>(
        &'a mut self,
        mode: PresetMode,
        window: &'a mut Window,
        cx: &'a mut Context<'app, Self>,
    ) -> PresetCx<'a, 'app> {
        PresetCx {
            mode,
            group: self.group.clone(),
            shell: self,
            window,
            app: cx,
            manual_applied: false,
            auto_applied: false,
            destination_panels: None,
            inherit_lite: false,
            keep_tabs: false,
            skipped: Vec::new(),
        }
    }

    /// The editor needs the actual released lengths in addition to the portable wishes.
    pub(super) fn preset_pixels(&self, cx: &gpui::App) -> (PresetTopology, f32) {
        (
            topology::raw_pixels(&self.dock.read(cx).dump(cx)),
            fit::dividers(2),
        )
    }

    /// Complete a legacy slot only inside the draft. Ordinary captures keep their original shape.
    pub(super) fn draft_slot(&self, tree: &mut PresetTopology, name: &str, cx: &gpui::App) {
        slots::from_layout(tree, &self.group, name, &self.backend.read(cx).layout);
    }

    /// Whether this window's MANUAL layout belongs to a preset that may be written.
    fn manual_preset(&self, cx: &gpui::App) -> bool {
        let b = self.backend.read(cx);
        self.applied_workspace_mode == WorkspaceMode::Classic
            && b.presets_writable
            && b.presets.groups.contains_key(&self.group)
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
        ctx.apply_sections(mode, &id, &sections, true);
        ctx.publish(state);
        ctx.shell.backend.update(ctx.app, |b, cx| {
            let before = b.stored_bars(&ctx.group, mode).cloned();
            b.presets
                .reconcile_dock_rows(&ctx.group, mode, &sections, |id| factory(mode, id));
            if before.as_ref() != b.stored_bars(&ctx.group, mode) {
                b.bars_changed(&ctx.group, mode, cx);
                b.bound_lite_selection();
            }
        });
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
        if let Some(reason) = self.preset_refusal(mode, cx) {
            // The new file is durable, but a refused adoption must leave the live selection
            // in the journal too. The acknowledgement queues this correction immediately.
            self.backend.update(cx, |b, c| {
                b.presets_dirty = true;
                c.notify();
            });
            return Err(reason);
        }
        let mut ctx = self.lease(mode, window, cx);
        let mut state = ctx.shell.backend.read(ctx.app).presets.clone();
        let group = ctx.group.clone();
        let leaving = state.active(&group, mode);
        if mode == PresetMode::Auto {
            let b = ctx.shell.backend.read(ctx.app);
            for other in other_auto_groups(&state, &group, |g| b.workspace_mode(g)) {
                if state.pending_first_apply.contains(&other) {
                    continue;
                }
                let local = ctx.capture_auto_group(&other);
                state.remember(&other, &leaving, local.clone());
                state.remember(&other, id, local);
            }
        }
        state.switch_plan(&group, mode, id, ctx.capture(mode, true), |_| {
            Sections::new()
        });
        if bridge::marked(&state, &group, mode) {
            ctx.shell.copy_editor_projection(mode, &leaving, id);
            if mode == PresetMode::Auto {
                ctx.shell.backend.update(ctx.app, |_, app| {
                    app.emit(AutoDockCopied {
                        source: leaving,
                        copy: id.clone(),
                    });
                });
            }
        }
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
            if !state.pending_first_apply.contains(other) {
                state.remember(other, &leaving, ctx.capture_auto_group(other));
            }
        }
        let plan = state.switch_plan(&group, mode, id, ctx.capture(mode, true), |id| {
            factory(mode, id)
        });
        if !ctx.stage_windows(&mut state) {
            return Err(PresetError::Malformed(
                "cannot capture current desktop".into(),
            ));
        }
        let removed = delete
            .then(|| state.remove_user(&moon_core::config::paths::user_presets_dir(), &leaving))
            .transpose()?;
        let appearing =
            crate::chrome::lite::hidden_mask(&ctx.shell.backend.read(ctx.app).bars(&group));
        ctx.apply(mode, id, &plan, true);
        let b = ctx.shell.backend.read(ctx.app);
        if appearing != 0
            && !b.bars(&group).effective.stored
            && !b.layout.lite_for(&group).is_some_and(|cfg| cfg.on)
        {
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
        if !ctx.stage_windows(&mut state) {
            return false;
        }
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
        let Some((group, id)) = state.undo_reset(generation) else {
            return false;
        };
        if ctx.group != group || state.active(&group, mode) != id {
            return false;
        }
        if !ctx.stage_windows(&mut state) {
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
        // A deferred first apply owns the target. There is no departing view to save yet.
        if !backend.presets_writable
            || !backend.presets.groups.contains_key(&self.group)
            || backend.presets.pending_first_apply.contains(&self.group)
        {
            self.apply_workspace_mode(next, window, cx);
            self.backend.update(cx, windows::schedule);
            self.backend
                .update(cx, crate::panels::instance::own::slots::republish);
            return;
        }
        let previous = self.applied_workspace_mode.into();
        let group = self.group.clone();
        let mut state = backend.presets.clone();
        let mut ctx = PresetCx {
            mode: previous,
            group: group.clone(),
            shell: self,
            window,
            app: cx,
            manual_applied: false,
            auto_applied: false,
            destination_panels: None,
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
        windows::rejoin(&mut state, &group, mode);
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
            || state.needs_prune(&group, mode)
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
        if self.editing.is_some() {
            return;
        }
        let b = self.backend.read(cx);
        if b.group_window_id(&self.group) == Some(self.window_handle.window_id())
            && !b.preset_windows.reserved.contains_key(&self.group)
            && windows::session(&b.presets, &self.group, self.applied_workspace_mode.into())
                .is_some_and(|s| s.claim.is_some())
        {
            self.backend.update(cx, windows::schedule);
        }
        let state = &self.backend.read(cx).presets;
        let pending_manual = self.applied_workspace_mode == WorkspaceMode::Classic
            && state
                .groups
                .get(&self.group)
                .is_some_and(|g| g.pending_manual_apply);
        let pending_auto =
            self.applied_workspace_mode == WorkspaceMode::AutoTrading && state.pending_auto_apply;
        if self.first_preset_scheduled
            || !(pending_auto
                || pending_manual
                || state.pending_first_apply.contains(&self.group)
                || state.needs_prune(&self.group, self.applied_workspace_mode.into()))
        {
            return;
        }
        self.first_preset_scheduled = true;
        let shell = cx.entity().downgrade();
        window.defer(cx, move |window, app| {
            let _ = shell.update(app, |shell, cx| {
                shell.first_preset_scheduled = false;
                if shell.editing.is_some() {
                    return;
                }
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
                } else if state.needs_prune(&ctx.group, mode) {
                    ctx.prune_dock(&state, mode);
                    ctx.publish(state);
                }
            });
        });
    }
}
