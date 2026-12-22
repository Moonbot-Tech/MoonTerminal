//! What the tours remember: whether each may still start by itself.
//!
//! The tours themselves live in the terminal (`moon-ui-gpui` `tour`); this module holds only what
//! must outlive a restart — the operator ticked «Don't show again» in the newcomer's tour, and the
//! Screener's has been shown. It is stored in `layout.toml` as `WindowLayout::tour`, an `Option` so
//! that a profile written before the tours existed loads unchanged and gets them like a new one.

use serde::{Deserialize, Serialize};

/// Persisted tour preferences.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TourCfg {
    /// The operator asked not to be shown the tour again. Only the automatic start obeys it: the
    /// «Tour» button in the Lite popup starts the tour whatever this says.
    pub disabled: bool,
    /// The tour of the Screener window has been shown, however it ended. It starts by itself once,
    /// when the window first opens; its «?» button starts it whatever this says.
    pub screener_seen: bool,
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
