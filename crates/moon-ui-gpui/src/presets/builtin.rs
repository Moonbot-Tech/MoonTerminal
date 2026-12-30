//! Shipped presets are ordinary versioned files parsed through the trusted local codec.

use include_dir::{Dir, include_dir};
use moon_core::config::presets::{
    Axis, BUILTIN_FULL_AUTO, Preset, PresetId, PresetMode, PresetNode, PresetTopology,
    parse_local_preset,
};
use std::sync::LazyLock;

pub(crate) static FILES: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/../../assets/presets");

/// The picker filters by mode, so each family keeps its order across file and label changes.
const PICKER_ORDER: &[&str] = &[
    "builtin.style_moonbot",
    "builtin.arbitrage",
    "builtin.scalping",
    BUILTIN_FULL_AUTO,
];

/// Validate and order the catalogue once. Invalid definitions must never apply partial layouts.
pub(crate) static BUILTINS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
    let mut presets: Vec<_> = FILES
        .files()
        .filter_map(|file| {
            let parsed = file
                .contents_utf8()
                .and_then(|text| parse_local_preset(text).ok());
            if parsed.is_none() {
                log::error!("invalid built-in preset {:?}", file.path());
            }
            parsed
        })
        .collect();
    presets.sort_by_key(|preset| {
        PICKER_ORDER
            .iter()
            .position(|id| *id == preset.id.0)
            .unwrap_or(PICKER_ORDER.len())
    });
    presets
});

/// A selection never crosses workspace families.
pub(crate) fn find(mode: PresetMode, id: &PresetId) -> Option<&'static Preset> {
    BUILTINS
        .iter()
        .find(|preset| preset.mode == mode && preset.id == *id)
}

/// A reopened panel with no remembered place uses its ready MANUAL column. Own blocks
/// have no built-in definition, so use the same natural width as the editor.
pub(crate) fn column_width(name: &str) -> Option<f32> {
    if let Some(kind) = moon_core::config::presets::ids::kind_of(name).filter(|kind| kind.is_own())
    {
        return moon_core::config::presets::allocate::need(kind).preferred[0];
    }
    /// Carry down the nearest fixed column, since a height inside it is not a width.
    fn find(node: &PresetNode, name: &str, width: Option<f32>) -> Option<f32> {
        match node {
            PresetNode::Panel { name: own, .. } => width.filter(|_| own == name),
            PresetNode::Tabs { panels, .. } => width.filter(|_| panels.iter().any(|n| n == name)),
            PresetNode::Split { axis, children, .. } => children.iter().find_map(|(child, _)| {
                let own = match child {
                    PresetNode::Panel { fixed_px, .. } | PresetNode::Split { fixed_px, .. } => {
                        *fixed_px
                    }
                    PresetNode::Tabs { .. } | PresetNode::Empty => None,
                };
                let width = if *axis == Axis::Horizontal {
                    own
                } else {
                    width
                };
                find(child, name, width)
            }),
            PresetNode::Empty => None,
        }
    }
    BUILTINS.iter().find_map(|preset| {
        let dock = preset.sections.get("manual_dock")?;
        let tree: PresetTopology = serde_json::from_value(dock.clone()).ok()?;
        find(&tree.center, name, None)
    })
}

#[cfg(test)]
mod tests;
