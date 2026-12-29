//! Live settings follow their own mode even while a workspace flip is in progress.

use moon_core::config::presets::{DockEngine, PresetMode};

use super::*;

/// Settings owned by the initiating or receiving group.
pub(crate) struct Blocks;

/// Defaults shared by every AUTO window.
pub(crate) struct AutoBlocks;

/// The live dump carries names alone. Record the engine beside it in the journal.
pub(super) fn set_engine(cx: &mut PresetCx<'_, '_>, mode: PresetMode, engine: Option<DockEngine>) {
    cx.shell.backend.update(cx.app, |b, app| {
        let live = match mode {
            PresetMode::Manual => &mut b.presets.group_mut(&cx.group).live_manual,
            PresetMode::Auto => &mut b.presets.live_auto,
        };
        if live.engine != engine {
            live.engine = engine;
            b.presets_dirty |= b.presets_writable;
            app.notify();
        }
    });
}

impl SectionGlue for Blocks {
    /// Window-local memory in both modes.
    fn key(&self) -> &'static str {
        "blocks"
    }

    /// Save only overrides so a shared choice can still change in another window.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let group = cx
            .shell
            .backend
            .read(cx.app)
            .presets
            .groups
            .get(&cx.group)?;
        let live = match cx.mode {
            PresetMode::Manual => &group.live_manual,
            PresetMode::Auto => &group.live_auto,
        };
        serde_json::to_value(&live.blocks).ok()
    }

    /// Replace the previous selection's overrides, including on reset.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(blocks) = serde_json::from_value(value.clone()) {
            cx.shell.backend.update(cx.app, |b, app| {
                let group = b.presets.group_mut(&cx.group);
                let live = match cx.mode {
                    PresetMode::Manual => &mut group.live_manual,
                    PresetMode::Auto => &mut group.live_auto,
                };
                if live.blocks != blocks {
                    live.blocks = blocks;
                    b.presets_dirty |= b.presets_writable;
                    app.notify();
                }
            });
        }
        ApplyReport::default()
    }
}

impl SectionGlue for AutoBlocks {
    /// Profile-wide AUTO memory.
    fn key(&self) -> &'static str {
        "auto_blocks"
    }

    /// Capture the fallback independently of this group's overrides.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        serde_json::to_value(&cx.shell.backend.read(cx.app).presets.live_auto.blocks).ok()
    }

    /// Replace only shared settings and wake every observing window.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        if let Ok(blocks) = serde_json::from_value(value.clone()) {
            cx.shell.backend.update(cx.app, |b, app| {
                if b.presets.live_auto.blocks != blocks {
                    b.presets.live_auto.blocks = blocks;
                    b.presets_dirty |= b.presets_writable;
                    app.notify();
                }
            });
        }
        ApplyReport::default()
    }
}
