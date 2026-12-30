//! Per-group control visibility and keyboard policy.

use moon_core::config::presets::sections::lite::LiteSectionPayload;
use moon_core::config::presets::{MINE_AUTO, MINE_MANUAL, PresetId, PresetState};
use moon_core::config::{WindowLayout, lite};

use super::*;

/// Local inheritance belongs to the migrated group, never to a portable preset file.
pub(in crate::shell::presets) fn inherits(state: &PresetState, group: &str, id: &PresetId) -> bool {
    matches!(id.0.as_str(), MINE_AUTO | MINE_MANUAL)
        && state
            .groups
            .get(group)
            .is_some_and(|g| g.inherited_lite == Some(true))
}

/// Restore absence only when the fallback still supplies the requested settings.
pub(in crate::shell::presets) fn restore(
    layout: &mut WindowLayout,
    group: &str,
    lite: LiteSectionPayload,
    inherited: bool,
) -> bool {
    if inherited && lite.cfg == lite::resolve(layout.lite.as_ref()) {
        return layout.lite_by_group.remove(group).is_some();
    }
    if layout.lite_by_group.get(group) == Some(&lite.cfg) {
        return false;
    }
    layout.lite_by_group.insert(group.to_owned(), lite.cfg);
    true
}

/// A pending preset can outlive its Shell. Read both controls from the same layout snapshot.
pub(crate) fn saved(layout: &WindowLayout, group: &str) -> LiteSectionPayload {
    LiteSectionPayload {
        cfg: lite::resolve(layout.lite_for(group)),
        silence_hidden_hotkeys: layout.lite_silences(group),
    }
}

/// Keep the controls and their shortcut policy in one change.
pub(crate) struct Lite;

impl SectionGlue for Lite {
    /// Match the Lite codec.
    fn key(&self) -> &'static str {
        "lite"
    }

    /// Resolve the shared legacy fallback before leaving.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let b = cx.shell.backend.read(cx.app);
        serde_json::to_value(saved(&b.layout, &cx.group)).ok()
    }

    /// Install the policy and visibility before bounding the selected order size.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(lite) = serde_json::from_value::<LiteSectionPayload>(value.clone()) {
            cx.shell.backend.update(cx.app, |b, app| {
                let previous = b
                    .layout
                    .lite_silence_by_group
                    .insert(cx.group.clone(), lite.silence_hidden_hotkeys);
                let policy_changed = previous != Some(lite.silence_hidden_hotkeys);
                let changed = restore(&mut b.layout, &cx.group, lite, cx.inherit_lite);
                b.layout_dirty |= changed || policy_changed;
                if (changed || policy_changed) && b.bound_lite_selection() {
                    b.mark_backend_dirty(app);
                }
                if changed {
                    crate::chrome::lite::publish_change(app);
                }
            });
        }
        ApplyReport::default()
    }
}
