//! Ordered adapters between the portable sections and a live workspace.

pub(crate) mod builtin;

use serde_json::Value;

use crate::shell::presets::{PresetCx, sections};

/// Names unavailable in this version, aggregated once per gesture.
#[derive(Default)]
pub(crate) struct ApplyReport {
    pub skipped: Vec<String>,
}

/// A view authority that can be captured without modifying the workspace.
pub(crate) trait SectionGlue: Sync {
    /// Stable codec key.
    fn key(&self) -> &'static str;
    /// Read the effective setting, including any legacy fallback.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value>;
    /// Apply a validated section without changing unrelated preferences.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport;
}

/// Panel identities must exist before their column settings are installed.
pub(crate) static GLUES: &[&dyn SectionGlue] = &[
    &sections::mode::Mode,
    &sections::look::MANUAL,
    &sections::look::AUTO,
    &sections::manual_dock::ManualDock,
    &sections::auto_dock::AutoDock,
    &sections::blocks::Blocks,
    &sections::blocks::AutoBlocks,
    &sections::chart_tabs::Tabs,
    &sections::chart_view::View,
    &sections::columns::Columns,
    &sections::lite::Lite,
    &sections::bars::BARS,
    &sections::bars::AUTO_BARS,
    &sections::detects::Detects,
];
