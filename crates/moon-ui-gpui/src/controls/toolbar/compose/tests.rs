//! Read the same rejection the toolbar supplies to the size caption.

use super::{Backend, RowState, core_config_rejection_caption};

/// Use the actual row snapshot, including the displayed core and the marked chart.
pub(crate) fn size_rejection(b: &Backend, group: &str, display: u64) -> Option<String> {
    let row = RowState::read(b, group, Some(display), Some(display));
    assert!(row.size_matches_display);
    core_config_rejection_caption(row.core_config_edit.as_ref()?.mismatches.as_ref())
        .map(|s| s.to_string())
}
