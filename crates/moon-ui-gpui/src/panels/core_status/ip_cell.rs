//! What one server address cell shows, resolved away from the renderer.
//!
//! The cell has THREE states and they mean different things, which is the whole reason this is a
//! module and not an `if` inside the row: the terminal knows the address and shows it, it knows
//! the address and the user has hidden the column, or it has no address at all. The renderer used
//! to collapse the last two into "draw nothing" — an unknown endpoint got an EMPTY fixed-width
//! slot with no glyph and no control — so a server the terminal could not name was indistinguishable
//! from a panel that had failed to draw. That is the question this module exists to answer.
//!
//! Masking is a PANEL-WIDE, transient user act rather than a per-server one, and it is not the
//! default. The panel shows addresses; hiding them is something the user does deliberately
//! before sharing a screen, from the toolbar IP button.
//! Nothing here is persisted, so a fresh panel always comes up showing addresses.

use std::net::IpAddr;

/// Fixed-length mask. The length is the point: a revealed address must not change the cell's width
/// by being longer or shorter than what was hidden.
pub(super) const IP_MASK: &str = "************";

/// Visible "no address" glyph. An empty cell used to look the same as a mask that failed to draw.
pub(super) const IP_ABSENT: &str = "\u{2014}";

/// A mask hides a known address. An unknown address always renders as a dash.
pub(super) fn ip_text(address: Option<IpAddr>, masked: bool) -> String {
    match address {
        None => IP_ABSENT.to_string(),
        Some(_) if masked => IP_MASK.to_string(),
        Some(address) => address.to_string(),
    }
}

/// What the column's ONE mask control offers, given the current state.
///
/// Pure, and deliberately kept out of the button that renders it, because this pairing is the one
/// place in the panel where a wrong answer is invisible. The per-row control this replaced had the
/// OPPOSITE default — it showed a struck-through eye while the address was hidden — so anyone
/// porting that code forward, or reading it in history, writes the inverse pairing. The result
/// compiles, renders and screenshots cleanly while telling the user the exact opposite of the
/// truth, and nothing downstream can catch it. Here, a test can.
///
/// Args:
///     masked: Whether the address column is currently hidden.
///
/// Returns:
///     The icon asset path and the locale key of its tooltip, in that order. The control names
///     what a click DOES, not what the column currently is: while nothing is hidden it offers to
///     hide, and only once the column is masked does it offer to show.
pub(super) fn mask_affordance(masked: bool) -> (&'static str, &'static str) {
    if masked {
        ("icons/eye.svg", "core_status.show_ip")
    } else {
        ("icons/eye-off.svg", "core_status.hide_ip")
    }
}

#[cfg(test)]
mod tests;
