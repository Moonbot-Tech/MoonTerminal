//! Live view adapters in the Shell's privacy boundary.

pub(crate) mod auto_dock;
pub(crate) mod bars;
pub(crate) mod blocks;
pub(crate) mod chart_tabs;
pub(crate) mod chart_view;
pub(crate) mod columns;
pub(crate) mod detects;
pub(crate) mod lite;
pub(crate) mod look;
pub(crate) mod manual_dock;
pub(crate) mod mode;

use serde_json::Value;

use super::PresetCx;
use crate::presets::{ApplyReport, SectionGlue};
