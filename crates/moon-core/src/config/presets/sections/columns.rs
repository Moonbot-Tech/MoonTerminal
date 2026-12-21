//! Per-window table visibility and ordering.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{decode, default_value};
use crate::config::presets::{PresetMode, SectionCodec};

/// Empty lists leave the corresponding table preference unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableColumns {
    pub visible: Vec<String>,
    pub order: Vec<String>,
}

/// Portable table preferences exclude widths even in a hand-edited file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnsSection {
    pub report: TableColumns,
    pub orders: TableColumns,
}

/// Per-window table visibility and ordering.
pub struct ColumnsCodec;

pub static COLUMNS: ColumnsCodec = ColumnsCodec;

impl SectionCodec for ColumnsCodec {
    /// Identify the payload in a preset file.
    fn key(&self) -> &'static str {
        "columns"
    }

    /// Require a compatible workspace and a valid ColumnsSection payload.
    fn validate(&self, v: &Value, mode: PresetMode) -> Result<(), String> {
        decode::<ColumnsSection>(self, v, mode).map(|_| ())
    }

    /// Visibility follows the profile while order belongs to each window.
    fn split_shared(&self, local: &mut Value) -> Option<Value> {
        let mut columns = ColumnsSection::deserialize(&*local).ok()?;
        let mut shared = ColumnsSection::default();
        shared.orders.visible = std::mem::take(&mut columns.orders.visible);
        shared.report.visible = std::mem::take(&mut columns.report.visible);
        *local = serde_json::to_value(columns).ok()?;
        serde_json::to_value(shared).ok()
    }

    /// The receiving window keeps its own order, including on the first visit.
    fn merge_shared(&self, local: &mut Value, shared: &Value) {
        if let (Ok(mut columns), Ok(shared)) = (
            ColumnsSection::deserialize(&*local),
            ColumnsSection::deserialize(shared),
        ) {
            columns.orders.visible = shared.orders.visible;
            columns.report.visible = shared.report.visible;
            *local = serde_json::json!(columns);
        }
    }

    /// Preserve current column choices until a preset specifies them.
    fn factory(&self, _mode: PresetMode) -> Value {
        default_value::<ColumnsSection>()
    }
}
