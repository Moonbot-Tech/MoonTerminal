//! Shell-owned state for interactive controls rendered in the terminal header.

use gpui::Context;

use super::Shell;

mod placement;
pub(super) use placement::Places;
pub(crate) use placement::{Place, Popup, State};

#[cfg(test)]
mod tests;

impl Shell {
    /// Only the two immovable selectors can use window-wide state without a placement.
    pub(crate) fn workspace_menu_open(&self) -> bool {
        self.header_workspace_mode_open
    }

    /// Construct the editor after the shell's own render lease has ended.
    pub(crate) fn preset_menu(
        &mut self,
        p: moon_ui::MoonPalette,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.preset_picker_open
            .then(|| self.preset_picker_content(p, window, cx))
    }

    /// Open or close the active-core selector without coupling dismissal to every content click.
    ///
    /// Args:
    ///     open: Whether the selector popover should remain visible.
    ///     cx: Shell context used to request a repaint after state changes.
    ///
    /// Returns:
    ///     Nothing; the controlled popover state is updated in place.
    pub(crate) fn set_header_core_selector_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.header_core_selector_open == open {
            return;
        }
        self.header_core_selector_open = open;
        cx.notify();
    }

    /// Open or close the header workspace-mode picker.
    ///
    /// Args:
    ///     open: Whether the picker menu should be visible.
    ///     cx: Shell context used to request a repaint after state changes.
    ///
    /// Returns:
    ///     Nothing; the controlled popover state is updated in place.
    pub(crate) fn set_header_workspace_mode_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.header_workspace_mode_open == open {
            return;
        }
        self.header_workspace_mode_open = open;
        cx.notify();
    }

    /// Close the market badge's picker (currency or deployer) once the badge stops being one — the
    /// core disconnected, its list shrank, or the header's core changed while the menu was open —
    /// so it does not reopen
    /// by itself when a picker is drawn again. Called from render, before the header is built.
    ///
    /// Args:
    ///     cx: Application context used to read the header's scoped core.
    pub(crate) fn reconcile_header_market_picker(&mut self, cx: &gpui::App) {
        if !self.header_market_open {
            return;
        }
        let b = self.backend.read(cx);
        let core = b.scoped_trade_core(&self.group);
        if !crate::chrome::market_badge::picker_available(core, &self.backend, cx) {
            self.header_market_open = false;
        }
    }

    /// Open or close the market badge's picker (currency or deployer) beside the core selector.
    ///
    /// Args:
    ///     open: Whether the picker menu should be visible.
    ///     cx: Shell context used to request a repaint after state changes.
    pub(crate) fn set_header_market_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.header_market_open == open {
            return;
        }
        self.header_market_open = open;
        cx.notify();
    }
}
