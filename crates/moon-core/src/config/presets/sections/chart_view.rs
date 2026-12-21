//! Portable display choices for docked charts. Markets and drawings never enter this schema.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{decode, default_value};
use crate::config::presets::{PresetMode, SectionCodec};
use crate::config::{ChartGraphicsCfg, ChartLabelsCfg};
use crate::market::CandleViewCfg;

/// A present kind resolves omitted display settings to the shipped defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KindView {
    pub candle_view: CandleViewCfg,
    pub chart_graphics: ChartGraphicsCfg,
    pub chart_labels: Box<ChartLabelsCfg>,
    pub orderbook_enabled: Option<bool>,
    pub show_zone: Option<bool>,
}

/// Absent kinds remain untouched. Detect streaming belongs only to Main.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChartViews {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main: Option<KindView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_to: Option<KindView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare: Option<KindView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_detects: Option<bool>,
}

/// Live config decoders tolerate damaged fields. Import must reject each silently
/// dropped key, truncated array and coerced primitive, allowing native f32 rounding.
fn retained(input: &Value, output: &Value) -> bool {
    match (input, output) {
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .all(|(k, v)| b.get(k).is_some_and(|o| retained(v, o))),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(v, o)| retained(v, o))
        }
        (Value::Number(a), Value::Number(b)) if b.is_f64() => a
            .as_f64()
            .zip(b.as_f64())
            .is_some_and(|(v, o)| v as f32 == o as f32),
        _ => input == output,
    }
}

/// Display-only projection of per-kind chart settings.
pub struct ChartViewCodec;
pub static CHART_VIEW: ChartViewCodec = ChartViewCodec;

impl SectionCodec for ChartViewCodec {
    /// Identify chart display settings on disk.
    fn key(&self) -> &'static str {
        "chart_view"
    }

    /// Kinds absent from the definition have no reset action.
    fn equivalent(&self, base: &Value, captured: &Value) -> bool {
        let (Ok(base), Ok(view)) = (
            ChartViews::deserialize(base),
            ChartViews::deserialize(captured),
        ) else {
            return base == captured;
        };
        (base.main.is_none() || base.main == view.main)
            && (base.add_to.is_none() || base.add_to == view.add_to)
            && (base.compare.is_none() || base.compare == view.compare)
            && (base.main_detects.is_none() || base.main_detects == view.main_detects)
    }

    /// Never admit permissive legacy-only fields or malformed live settings.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        let view = decode::<ChartViews>(self, v, mode)?;
        if [&view.main, &view.add_to, &view.compare]
            .into_iter()
            .flatten()
            .any(|k| k.candle_view.carried_lines.is_some())
            || !retained(v, &serde_json::json!(view))
        {
            return Err("invalid or unsupported chart view field".into());
        }
        Ok(())
    }

    /// Strip personal row titles while retaining module choices, styles and placement.
    fn sanitize(&self, v: &mut Value) {
        if let Ok(mut view) = ChartViews::deserialize(&*v) {
            for kind in [&mut view.main, &mut view.add_to, &mut view.compare]
                .into_iter()
                .flatten()
            {
                for row in &mut kind.chart_labels.rows {
                    row.name.clear();
                }
            }
            *v = serde_json::json!(view);
        }
    }

    /// Missing sections leave all open charts alone.
    fn factory(&self, _mode: PresetMode) -> Value {
        default_value::<ChartViews>()
    }
}
