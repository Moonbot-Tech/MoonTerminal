//! Typed adapters for the individual settings carried by a preset.

pub mod auto_dock;
pub mod bars;
pub mod blocks;
pub mod chart_tabs;
pub mod chart_view;
pub mod columns;
pub mod detects;
pub mod lite;
pub mod look;
pub mod manual_dock;
pub mod mode;
pub mod windows;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{PresetMode, PresetTopology, SectionCodec};

/// Expand omitted defaults and round to the same native precision as the live view.
fn equivalent<T: DeserializeOwned + PartialEq>(base: &Value, captured: &Value) -> bool {
    base == captured
        || T::deserialize(base)
            .ok()
            .zip(T::deserialize(captured).ok())
            .is_some_and(|(a, b)| a == b)
}

/// Compare docks as the window shows them.
fn equivalent_dock(base: &Value, captured: &Value) -> bool {
    base == captured
        || PresetTopology::deserialize(base)
            .ok()
            .zip(PresetTopology::deserialize(captured).ok())
            .is_some_and(|(a, b)| a.matches(&b))
}

/// Construct a fresh portable section using the live type's defaults.
fn default_value<T: Default + Serialize>() -> Value {
    serde_json::to_value(T::default()).expect("section defaults are JSON compatible")
}

/// Reject unknown keys and list entries dropped by lenient live settings.
fn check_keys(input: &Value, output: &Value) -> Result<(), String> {
    match input {
        Value::Object(fields) => {
            for (key, value) in fields {
                let field = output
                    .get(key)
                    .ok_or_else(|| format!("unknown field {key}"))?;
                check_keys(value, field)?;
            }
        }
        Value::Array(items) => {
            let array = output.as_array().ok_or("expected a list")?;
            if items.len() != array.len() {
                return Err("list entries were dropped".into());
            }
            for (item, field) in items.iter().zip(array) {
                check_keys(item, field)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Apply strict import rules to types also used in permissive layout files.
fn validate_settings<T: DeserializeOwned + Serialize>(
    codec: &dyn SectionCodec,
    value: &Value,
    mode: PresetMode,
) -> Result<T, String> {
    let settings: T = decode(codec, value, mode)?;
    let output = serde_json::to_value(&settings).map_err(|error| error.to_string())?;
    check_keys(value, &output)?;
    Ok(settings)
}

/// Check mode membership before decoding a borrowed section into its native type.
fn decode<T: DeserializeOwned>(
    codec: &dyn SectionCodec,
    value: &Value,
    mode: PresetMode,
) -> Result<T, String> {
    if !codec.modes().contains(&mode) {
        return Err(format!("{} is unavailable in {mode:?} mode", codec.key()));
    }
    T::deserialize(value).map_err(|error| error.to_string())
}

/// Unavailable names are shown in a one-line notice, never as unbounded rich content.
pub(super) fn valid_identifier(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.contains(char::is_control)
        && !name.contains(['\u{2028}', '\u{2029}'])
}

/// A marked button panel needs a row-aware reader even when empty. Older unmarked
/// docks treat this name as an unknown slot and must retain their original format.
fn dock_format(value: &Value) -> u32 {
    let Ok(dock) = PresetTopology::deserialize(value) else {
        return 1;
    };
    let names = dock.panel_names();
    if dock.engine.is_some()
        && names
            .iter()
            .any(|name| super::ids::kind_of(name).is_some_and(super::ids::BlockKind::is_own))
    {
        super::format::OWN_FORMAT
    } else if dock.engine.is_some() && names.iter().any(|name| bars::panel_name(name)) {
        bars::FORMAT
    } else if dock.engine.is_some()
        || names
            .iter()
            .any(|name| super::ids::is_copy(name) && !bars::panel_name(name))
    {
        2
    } else {
        1
    }
}

/// Both docks share the same size units and differ only in mode.
fn validate_dock(codec: &dyn SectionCodec, value: &Value, mode: PresetMode) -> Result<(), String> {
    let topology: PresetTopology = decode(codec, value, mode)?;
    validate_topology(&topology, mode)
}

/// Separate docks obey the same instance, fraction and tab rules as the main window.
fn validate_topology(topology: &PresetTopology, mode: PresetMode) -> Result<(), String> {
    if topology.engine.is_none()
        && topology
            .panel_names()
            .iter()
            .any(|n| super::ids::is_copy(n))
    {
        return Err("dock copies require the editor engine".into());
    }
    if topology.rail_width.is_some_and(|width| {
        mode != PresetMode::Auto || crate::config::clamp_auto_workspace_rail_width(width) != width
    }) {
        return Err("invalid Auto rail width".into());
    }
    if !topology.valid_fractions() || !topology.panel_names().iter().all(|n| valid_identifier(n)) {
        return Err("invalid dock sizes, duplicate panel or active tab".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
