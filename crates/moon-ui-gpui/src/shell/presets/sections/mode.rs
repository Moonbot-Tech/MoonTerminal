//! Workspace mode is persisted separately from the dock it selects.

use moon_core::config::presets::PresetMode;

use super::*;

/// Route mode changes through the workspace revision publisher.
pub(crate) struct Mode;

impl SectionGlue for Mode {
    /// Match the workspace codec.
    fn key(&self) -> &'static str {
        "mode"
    }

    /// The applied mode still describes the departing dock during reconciliation.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        serde_json::to_value(PresetMode::from(cx.shell.applied_workspace_mode)).ok()
    }

    /// Avoid generating a second mode transition on restore.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(mode) = serde_json::from_value::<PresetMode>(value.clone())
            && cx.shell.backend.read(cx.app).workspace_mode(&cx.group) != mode.into()
        {
            cx.shell.backend.update(cx.app, |b, app| {
                b.set_workspace_mode(&cx.group, mode.into(), app)
            });
        }
        ApplyReport::default()
    }
}
