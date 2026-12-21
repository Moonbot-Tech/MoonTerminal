//! Per-group control visibility and keyboard policy.

use moon_core::config::presets::sections::lite::LiteSectionPayload;

use super::*;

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
        serde_json::to_value(LiteSectionPayload {
            cfg: b.lite_cfg(&cx.group),
            silence_hidden_hotkeys: b.layout.lite_silences(&cx.group),
        })
        .ok()
    }

    /// Install the policy before edit_lite bounds the selected order size.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(lite) = serde_json::from_value::<LiteSectionPayload>(value.clone()) {
            cx.shell.backend.update(cx.app, |b, app| {
                let previous = b
                    .layout
                    .lite_silence_by_group
                    .insert(cx.group.clone(), lite.silence_hidden_hotkeys);
                let policy_changed = previous != Some(lite.silence_hidden_hotkeys);
                b.layout_dirty |= policy_changed;
                if b.layout.lite_for(&cx.group) != Some(&lite.cfg) {
                    b.edit_lite(&cx.group, |cfg| *cfg = lite.cfg, app);
                } else if policy_changed && b.bound_lite_selection() {
                    b.mark_backend_dirty(app);
                }
            });
        }
        ApplyReport::default()
    }
}
