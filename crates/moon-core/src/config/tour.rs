//! The newcomer tour's persisted switch: whether it starts by itself.
//!
//! The tour itself lives in the terminal (`moon-ui-gpui` `tour`); this module holds only the one
//! fact that must outlive a restart — the operator ticked «Don't show again». It is stored in
//! `layout.toml` as `WindowLayout::tour`, an `Option` so that a profile written before the tour
//! existed loads unchanged and gets the tour like a new one.

use serde::{Deserialize, Serialize};

/// Persisted tour preferences.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TourCfg {
    /// The operator asked not to be shown the tour again. Only the automatic start obeys it: the
    /// «Tour» button in the Lite popup starts the tour whatever this says.
    pub disabled: bool,
}

/// Whether the tour may start by itself.
///
/// Args:
///     stored: The stored section; `None` is a profile that never touched the tour.
///
/// Returns:
///     `false` only when the operator turned the automatic start off.
pub fn auto_start(stored: Option<&TourCfg>) -> bool {
    !stored.is_some_and(|cfg| cfg.disabled)
}

#[cfg(test)]
mod tests;
