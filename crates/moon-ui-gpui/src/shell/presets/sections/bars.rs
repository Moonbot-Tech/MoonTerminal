//! Manual placements belong to one window. AUTO placements follow the profile's shared dock.

use moon_core::config::presets::{
    SectionCodec,
    sections::bars::{self, BarsCodec, BarsSection},
};
use serde::Deserialize;

use super::{ApplyReport, PresetCx, SectionGlue, Value};

pub(crate) use bars::{AUTO_BARS, BARS};

impl SectionGlue for BarsCodec {
    /// Match the key and scope chosen by the portable codec.
    fn key(&self) -> &'static str {
        SectionCodec::key(self)
    }

    /// Leave inherited controls absent on capture, including Save as and mode changes.
    fn capture(&self, cx: &mut PresetCx<'_, '_>) -> Option<Value> {
        let b = cx.shell.backend.read(cx.app);
        serde_json::to_value(b.stored_bars(&cx.group, cx.mode)?).ok()
    }

    /// An absent key never reaches this adapter. Only the explicit marker cancels an override.
    fn apply(&self, value: &Value, cx: &mut PresetCx<'_, '_>) -> ApplyReport {
        let rows = if bars::is_marker(SectionCodec::key(self), value) {
            None
        } else if let Ok(rows) = BarsSection::deserialize(value) {
            Some(rows)
        } else {
            return ApplyReport::default();
        };
        cx.shell.backend.update(cx.app, |b, app| {
            b.install_bars(&cx.group, cx.mode, rows, app);
        });
        ApplyReport::default()
    }
}
