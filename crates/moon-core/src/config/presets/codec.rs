//! Registry of section schemas shared by import, export and preset switching.

use serde_json::Value;

use super::sections::{
    auto_dock::AUTO_DOCK,
    bars::{AUTO_BARS, BARS},
    blocks::{AUTO_BLOCKS, BLOCKS},
    chart_tabs::CHART_TABS,
    chart_view::CHART_VIEW,
    columns::COLUMNS,
    detects::DETECTS,
    lite::LITE,
    look::{AUTO_LOOK, LOOK},
    manual_dock::MANUAL_DOCK,
    mode::MODE,
    windows::{AUTO_WINDOWS, WINDOWS},
};
use super::{PresetMode, SectionScope, Sections};

/// The complete portable contract of a single view setting.
pub trait SectionCodec: Sync {
    /// Stable key in the sections map.
    fn key(&self) -> &'static str;

    /// Workspace modes that can consume this section.
    fn modes(&self) -> &'static [PresetMode] {
        &[PresetMode::Manual, PresetMode::Auto]
    }

    /// Most view settings belong to a single group window.
    fn scope(&self) -> SectionScope {
        SectionScope::Group
    }

    /// Supply a reset target only when another section implies this one.
    fn implicit(&self, _definition: &Sections) -> Option<Value> {
        None
    }

    /// Lowest wire version that can represent this payload.
    fn format(&self, _v: &Value) -> u32 {
        1
    }

    /// Extract profile-wide fields from an otherwise group-local payload.
    fn split_shared(&self, _local: &mut Value) -> Option<Value> {
        None
    }

    /// Restore the shared fields on top of a local override or its factory payload.
    fn merge_shared(&self, _local: &mut Value, _shared: &Value) {}

    /// Reject a malformed payload or a section incompatible with the envelope mode.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String>;

    /// Compare the effects of resetting a captured value to its definition.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        base == captured
    }

    /// Strip local references on export when the schema contains any.
    fn sanitize(&self, _v: &mut Value) {}

    /// Supply the section's initial value for a supported mode.
    fn factory(&self, mode: PresetMode) -> Value;
}

/// Register each portable section once, independently of UI integration.
pub static CODECS: &[&dyn SectionCodec] = &[
    &LITE,
    &BARS,
    &AUTO_BARS,
    &MODE,
    &LOOK,
    &AUTO_LOOK,
    &MANUAL_DOCK,
    &AUTO_DOCK,
    &BLOCKS,
    &AUTO_BLOCKS,
    &WINDOWS,
    &AUTO_WINDOWS,
    &DETECTS,
    &COLUMNS,
    &CHART_TABS,
    &CHART_VIEW,
];

/// Unknown keys have no local validation or export rules.
pub fn codec(key: &str) -> Option<&'static dyn SectionCodec> {
    CODECS.iter().copied().find(|section| section.key() == key)
}
