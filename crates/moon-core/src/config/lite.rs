//! Lite mode: a terminal-wide switch between the full main window and a trimmed one for newcomers.
//!
//! Full mode is the terminal exactly as it always was. Lite shows only the header and toolbar
//! controls the operator ticked in the "Controls display" popup, plus a chosen number of order-size
//! and sell-preset buttons. The configuration describes LITE ONLY: nothing here can hide anything
//! in Full mode.
//!
//! Visibility is stored as OVERRIDES over a per-control default the UI registry owns
//! (`moon-ui-gpui` `chrome::lite`), keyed by a stable control id. A control added in a later build
//! is therefore absent from every saved map and resolves to its own newcomer default, with no
//! migration; resetting to the newcomer set is clearing the map.
//!
//! Persisted in `layout.toml` as an `Option` on purpose: an ABSENT section is a profile that
//! predates Lite and resolves to Full, so an upgrade never hides what an existing user reads,
//! while a brand-new profile is seeded with Lite on ([`first_run_lite`]) — a seed, never an
//! override of a stored value.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::ProfileAge;
use super::groups::GroupTradeSettings;

/// Fewest order-size buttons Lite may show. Never zero: an order always has a size, and a size the
/// operator cannot see is exactly what Lite must not produce.
pub const SIZE_BUTTONS_MIN: usize = 1;
/// Most order-size buttons — every F slot there is.
pub const SIZE_BUTTONS_MAX: usize = 6;
/// Order-size buttons a newcomer starts with.
pub const SIZE_BUTTONS_DEFAULT: usize = 3;
/// Fewest sell-preset buttons Lite may show; zero leaves the take profit as the only exit target.
pub const SELL_BUTTONS_MIN: usize = 0;
/// Most sell-preset buttons — every S slot there is.
pub const SELL_BUTTONS_MAX: usize = 6;
/// Sell-preset buttons a newcomer starts with: S1-S3, the developer's newcomer set of 19.12, in
/// which they are the exit targets on screen and the main take-profit button is hidden.
pub const SELL_BUTTONS_DEFAULT: usize = 3;

/// Persisted Lite-mode configuration.
///
/// The counts are stored as written and clamped on every read ([`Self::size_buttons`],
/// [`Self::sell_buttons`]), so a hand-edited `size_buttons = 0` still shows one button rather than
/// none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiteCfg {
    /// Whether the main window runs in Lite. `false` is Full mode.
    pub on: bool,
    /// Order-size buttons Lite shows, the first N of F1-F6.
    pub size_buttons: usize,
    /// Sell-preset buttons Lite shows, the first N of S1-S6.
    pub sell_buttons: usize,
    /// Per-control visibility overrides, keyed by the UI registry's stable control id. Only values
    /// that differ from the control's own Lite default are stored.
    pub controls: BTreeMap<String, bool>,
}

impl Default for LiteCfg {
    /// Full mode with the newcomer set prepared, so switching Lite on shows the beginner layout.
    fn default() -> Self {
        Self {
            on: false,
            size_buttons: SIZE_BUTTONS_DEFAULT,
            sell_buttons: SELL_BUTTONS_DEFAULT,
            controls: BTreeMap::new(),
        }
    }
}

impl LiteCfg {
    /// Order-size buttons Lite shows, clamped into `1..=6`.
    pub fn size_buttons(&self) -> usize {
        self.size_buttons.clamp(SIZE_BUTTONS_MIN, SIZE_BUTTONS_MAX)
    }

    /// Sell-preset buttons Lite shows, clamped into `0..=6`.
    pub fn sell_buttons(&self) -> usize {
        self.sell_buttons.clamp(SELL_BUTTONS_MIN, SELL_BUTTONS_MAX)
    }

    /// Set the order-size button count, clamped into `1..=6`.
    pub fn set_size_buttons(&mut self, count: usize) {
        self.size_buttons = count.clamp(SIZE_BUTTONS_MIN, SIZE_BUTTONS_MAX);
    }

    /// Set the sell-preset button count, clamped into `0..=6`.
    pub fn set_sell_buttons(&mut self, count: usize) {
        self.sell_buttons = count.clamp(SELL_BUTTONS_MIN, SELL_BUTTONS_MAX);
    }

    /// Whether Lite shows the control stored under `key`.
    ///
    /// Args:
    ///     key: The control's stable id.
    ///     default: The control's own Lite default, which an absent key resolves to.
    pub fn shows(&self, key: &str, default: bool) -> bool {
        self.controls.get(key).copied().unwrap_or(default)
    }

    /// Record whether Lite shows the control stored under `key`.
    ///
    /// A value equal to the default removes the override instead of storing it, so the map holds
    /// only real choices and a later change of a default reaches everyone who never touched it.
    pub fn set_shown(&mut self, key: &str, default: bool, shown: bool) {
        if shown == default {
            self.controls.remove(key);
        } else {
            self.controls.insert(key.to_string(), shown);
        }
    }

    /// Restore the newcomer set: every control at its default and both counts at theirs. The
    /// Full/Lite switch itself is left where it is.
    pub fn reset_to_newcomer(&mut self) {
        self.controls.clear();
        self.size_buttons = SIZE_BUTTONS_DEFAULT;
        self.sell_buttons = SELL_BUTTONS_DEFAULT;
    }
}

/// Resolve the stored section into the configuration in force.
///
/// Args:
///     stored: The `layout.toml` section, `None` when the file has none.
///
/// Returns:
///     The stored configuration, or Full mode with the newcomer set prepared.
pub fn resolve(stored: Option<&LiteCfg>) -> LiteCfg {
    stored.cloned().unwrap_or_default()
}

/// The order-size and sell-preset button counts on screen, or `None` in Full mode where all six of
/// each are shown and nothing needs bounding.
///
/// Args:
///     stored: The `layout.toml` section, `None` when the file has none.
///
/// Returns:
///     `(size_buttons, sell_buttons)` while Lite is on.
pub fn lite_limits(stored: Option<&LiteCfg>) -> Option<(usize, usize)> {
    stored
        .filter(|cfg| cfg.on)
        .map(|cfg| (cfg.size_buttons(), cfg.sell_buttons()))
}

/// Decide the Lite section a layout should be seeded with, if any.
///
/// The twin of `first_run_workspace_mode`: a brand-new profile opens in Lite, because a newcomer
/// meets the terminal there first; an established profile with no section stays in Full, because
/// hiding controls an existing user relies on would be a regression they never asked for.
///
/// Args:
///     age: Whether any file of a configured profile existed at launch.
///     stored: The section already in the layout, if the file carried one.
///
/// Returns:
///     `Some` section to write into the layout, or `None` to leave it exactly as loaded.
pub fn first_run_lite(age: ProfileAge, stored: Option<&LiteCfg>) -> Option<LiteCfg> {
    match (age, stored) {
        (ProfileAge::FirstRun, None) => Some(LiteCfg {
            on: true,
            ..LiteCfg::default()
        }),
        (ProfileAge::FirstRun, Some(_)) | (ProfileAge::Established, _) => None,
    }
}

/// Bound one manual-trading generation to the buttons Lite shows.
///
/// An order must never go out at a size or a sell preset the operator cannot see. A selected size
/// past the last visible button moves ONTO the last visible one — the nearest size still on
/// screen; an engaged sell preset past the visible ones drops back to the main take profit — the
/// TP button's value, which the order carries even while Lite hides that button (the newcomer set
/// does), exactly as in Full with no S slot engaged. Everything else is left exactly as stored.
///
/// Args:
///     trade: The generation to bound, a group's or a core's own.
///     size_buttons: Order-size buttons on screen, at least one.
///     sell_buttons: Sell-preset buttons on screen.
///
/// Returns:
///     Whether anything changed.
pub fn bound_trade_selection(
    trade: &mut GroupTradeSettings,
    size_buttons: usize,
    sell_buttons: usize,
) -> bool {
    let mut changed = false;
    let last_size = size_buttons.clamp(SIZE_BUTTONS_MIN, SIZE_BUTTONS_MAX) - 1;
    if trade.order_size_sel > last_size {
        trade.order_size_sel = last_size;
        changed = true;
    }
    // Slots are one-based: slot N is on screen while N <= the visible count.
    if trade
        .exit
        .fixed_sell_slot
        .is_some_and(|slot| slot > sell_buttons)
    {
        trade.exit.fixed_sell_slot = None;
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests;
