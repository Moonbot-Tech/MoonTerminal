//! Destination-independent chart strip membership.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::presets::{PresetMode, SectionCodec};

/// The only tab facts that can travel between profiles. A comparison needs a local anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabKind {
    Main,
    Add,
    Custom,
}

/// Validate the list without losing known siblings when a newer client adds a kind.
/// Keep unavailable names until the UI can report them together with skipped panels.
pub fn split(value: &Value) -> Result<(Vec<TabKind>, Vec<String>), String> {
    let items = value.as_array().ok_or("expected chart tab list")?;
    let mut seen = std::collections::HashSet::new();
    let mut kinds = Vec::new();
    let mut skipped = Vec::new();
    for item in items {
        let name = item
            .as_str()
            .filter(|s| super::valid_identifier(s))
            .ok_or("invalid chart tab name")?;
        if !seen.insert(name) {
            return Err("duplicate chart tab kind".into());
        }
        match TabKind::deserialize(item) {
            Ok(kind) => kinds.push(kind),
            Err(_) => skipped.push(name.to_owned()),
        }
    }
    Ok((kinds, skipped))
}

/// Generic tabs have neither a market nor a strategy identifier.
pub struct ChartTabsCodec;

pub static CHART_TABS: ChartTabsCodec = ChartTabsCodec;

impl SectionCodec for ChartTabsCodec {
    /// Match the workspace chart strip.
    fn key(&self) -> &'static str {
        "chart_tabs"
    }

    /// Each kind expresses presence only, never a count.
    fn validate(&self, v: &Value, _mode: PresetMode) -> Result<(), String> {
        split(v).map(|_| ())
    }

    /// Additive reset leaves extra open tabs intact.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        let (Ok((wanted, _)), Ok((present, _))) = (split(base), split(captured)) else {
            return base == captured;
        };
        wanted.iter().all(|kind| present.contains(kind))
    }

    /// Rebuild the allowlist even when exporting an older, manually edited local capture.
    fn sanitize(&self, v: &mut Value) {
        if let Some(items) = v.as_array_mut() {
            let mut kinds = Vec::new();
            for item in items.iter() {
                if let Ok(kind) = TabKind::deserialize(item) {
                    if !kinds.contains(&kind) {
                        kinds.push(kind);
                    }
                }
            }
            *v = serde_json::json!(kinds);
        }
    }

    /// An empty request never removes an existing tab.
    fn factory(&self, _mode: PresetMode) -> Value {
        serde_json::json!([])
    }
}
