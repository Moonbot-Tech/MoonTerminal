//! Resolve the committed appearance before opening a host and at the same boundary as its dock.

use std::collections::HashMap;

use moon_core::config::{
    AppConfig,
    presets::{PresetMode, PresetState, sections::look::LookSection},
};

use super::*;
use crate::{
    Backend,
    design::window_look::{Look, WorkspaceLooks},
    shell::presets::factory,
};

/// Two addresses for the same UI, with group and profile memory respectively.
pub(crate) struct Appearance(PresetMode);
pub(crate) static MANUAL: Appearance = Appearance(PresetMode::Manual);
pub(crate) static AUTO: Appearance = Appearance(PresetMode::Auto);

/// Use exactly the same memory and defaults as a later selection, without capturing a dock.
fn saved(state: &PresetState, group: &str, mode: PresetMode) -> Look {
    let id = state.active(group, mode);
    let sections = state.resolved(group, &id, |id| factory(mode, id));
    LookSection::from_sections(mode, &sections).into()
}

/// Both modes are ready before the first active window or detached chart requests its colours.
fn restored(state: &PresetState, group: &str, auto: Look) -> WorkspaceLooks {
    let mut row = WorkspaceLooks::default();
    row.set(
        PresetMode::Manual.into(),
        saved(state, group, PresetMode::Manual),
    );
    row.set(PresetMode::Auto.into(), auto);
    row
}

/// Startup cannot wait for the first layout pass: it already needs the background and zoom.
pub(crate) fn initial(state: &PresetState, cfg: &AppConfig) -> HashMap<String, WorkspaceLooks> {
    let auto = saved(state, "", PresetMode::Auto);
    let mut rows = HashMap::new();
    for group in crate::window::group_window::groups(cfg)
        .into_iter()
        .chain(cfg.servers.iter().map(|server| server.group.clone()))
    {
        rows.entry(group.clone())
            .or_insert_with(|| restored(state, &group, auto));
    }
    rows
}

impl Backend {
    /// A newly configured group joins the already selected AUTO preset. A closed peer may
    /// also have been reassigned by deletion or by a saved edit in another window.
    pub(crate) fn ensure_window_look(&mut self, group: &str) {
        if !self.window_looks.contains_key(group)
            || self
                .presets
                .groups
                .get(group)
                .is_some_and(|g| g.pending_manual_apply)
        {
            let auto = saved(&self.presets, group, PresetMode::Auto);
            let manual = saved(&self.presets, group, PresetMode::Manual);
            let row = self.window_looks.entry(group.into()).or_default();
            row.set(PresetMode::Manual.into(), manual);
            row.set(PresetMode::Auto.into(), auto);
        }
    }
}

/// A full AUTO selection is applied only once. Its other windows may be closed or in MANUAL.
pub(in crate::shell::presets) fn install(cx: &mut PresetCx<'_, '_>, mode: PresetMode, look: Look) {
    cx.shell.backend.update(cx.app, |b, _| {
        let row = b.window_looks.entry(cx.group.clone()).or_default();
        match mode {
            PresetMode::Manual => row.set(mode.into(), look),
            PresetMode::Auto => {
                for row in b.window_looks.values_mut() {
                    row.set(mode.into(), look);
                }
            }
        }
    });
}

impl SectionGlue for Appearance {
    /// Share the wire contract with the editor and codec.
    fn key(&self) -> &'static str {
        LookSection::key(self.0)
    }

    /// Omit a common look from legacy snapshots. An explicit common edit may still be
    /// masking an own theme or scale in the definition and must survive another capture.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let b = cx.shell.backend.read(cx.app);
        let choice = LookSection::from(b.look_of(&cx.group, self.0.into()));
        if choice == LookSection::default() {
            let memory = match self.0 {
                PresetMode::Manual => {
                    let group = b.presets.groups.get(&cx.group)?;
                    group.memory.get(&group.active_manual)
                }
                PresetMode::Auto => b.presets.auto_memory.get(&b.presets.active_auto),
            };
            if !memory?.contains_key(self.key()) {
                return None;
            }
        }
        Some(serde_json::json!(choice))
    }

    /// Publication by the selection owner wakes all registered hosts after the dock is ready.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        install(cx, self.0, LookSection::read(value).into());
        ApplyReport::default()
    }
}
