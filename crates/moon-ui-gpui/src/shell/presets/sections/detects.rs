//! Detection card appearance is independent of the incoming feed revision.

use super::*;

/// Update the same store as the card settings popup.
pub(crate) struct Detects;

impl SectionGlue for Detects {
    /// Match the detection codec.
    fn key(&self) -> &'static str {
        "detects"
    }

    /// Read this group's current display settings.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let b = cx.shell.backend.read(cx.app);
        if b.block_for_mode(&cx.group, "Detects", cx.mode)
            .and_then(|e| e.settings.as_ref())
            .is_some()
        {
            return None;
        }
        serde_json::to_value(b.detects_view.group(&cx.group)).ok()
    }

    /// Wake the panel even if only its card size changed.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(view) = serde_json::from_value(value.clone()) {
            cx.shell.backend.update(cx.app, |b, app| {
                if b.block_for_mode(&cx.group, "Detects", cx.mode)
                    .and_then(|e| e.settings.as_ref())
                    .is_none()
                    && b.detects_view.group(&cx.group) != view
                {
                    b.detects_view.set_group(&cx.group, view);
                    b.detects_view_dirty = true;
                    app.notify();
                }
            });
        }
        ApplyReport::default()
    }
}
