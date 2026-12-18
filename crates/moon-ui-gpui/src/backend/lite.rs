//! Lite mode on the Backend: the persisted configuration's writer, and the rule that no order goes
//! out at a size or sell preset the operator cannot see.
//!
//! The configuration itself is `layout.lite` — one copy, persisted with the layout. A change is
//! published on [`crate::chrome::lite::LiteBus`] rather than through the backend notify, so it
//! wakes the chrome that observes it and nothing else.
//!
//! # Why the selection is bounded on a tick as well
//!
//! A selected F slot or engaged S slot can land past the visible buttons by more routes than this
//! module owns: the Settings window applying a whole candidate config (`settings::apply`), a
//! Moonbot settings import, the station, Telegram and key-change paths that each replace
//! `Backend::config` wholesale, and a core switching on its own manual sizes with a generation
//! stored before Lite. Hooking each of those writers would spread one rule over eight files that
//! know nothing about Lite. So [`Backend::bound_lite_selection`] runs at every Lite change (the
//! immediate case) AND on the 100 ms coordination tick, where it costs one `Option` check in Full
//! mode and a few integer compares per group and core in Lite, and dirties nothing unless it
//! actually moved a selection. The hotkeys refuse a hidden slot outright (`hotkeys::apply`).
//!
//! A moved selection stays where it was moved when the operator switches back to Full: it really
//! changed, and orders already went out with it, so Full shows the selection in force rather than
//! restoring the one Lite displaced.

use moon_core::config::LiteCfg;
use moon_core::config::lite::{self, bound_trade_selection};

use crate::Backend;

impl Backend {
    /// The Lite configuration in force: the stored section, or Full mode when there is none.
    pub(crate) fn lite_cfg(&self) -> LiteCfg {
        lite::resolve(self.layout.lite.as_ref())
    }

    /// Whether the F-slot `index` (zero-based) has a button on screen.
    ///
    /// Full mode shows all six; Lite shows the first `size_buttons`.
    pub(crate) fn lite_size_slot_on_screen(&self, index: usize) -> bool {
        lite::lite_limits(self.layout.lite.as_ref()).is_none_or(|(sizes, _)| index < sizes)
    }

    /// Whether the S-slot `index` (zero-based) has a button on screen.
    pub(crate) fn lite_sell_slot_on_screen(&self, index: usize) -> bool {
        lite::lite_limits(self.layout.lite.as_ref()).is_none_or(|(_, sells)| index < sells)
    }

    /// Apply one edit to the Lite configuration, persist it and publish it.
    ///
    /// Args:
    ///     edit: The change, applied to the configuration in force.
    ///     cx: Backend context, for the publication and a repaint when a selection had to move.
    ///
    /// Returns:
    ///     Nothing; an edit that changes nothing writes and publishes nothing.
    pub(crate) fn edit_lite(
        &mut self,
        edit: impl FnOnce(&mut LiteCfg),
        cx: &mut gpui::Context<Self>,
    ) {
        let mut cfg = self.lite_cfg();
        edit(&mut cfg);
        if self.layout.lite.as_ref() == Some(&cfg) {
            return;
        }
        self.layout.lite = Some(cfg);
        self.layout_dirty = true;
        // Bounded BEFORE the publication, so the first frame that draws fewer buttons already draws
        // the selection that the next order will use.
        if self.bound_lite_selection() {
            self.mark_backend_dirty(cx);
        }
        crate::chrome::lite::publish_change(cx);
    }

    /// Move every selected size and engaged sell preset onto the buttons Lite shows.
    ///
    /// Every generation an order can be sized from is bounded: each group's, and each core's own
    /// (enabled or not, since the switch can flip back on and the active core can change), in the
    /// live config and in an open Settings draft alike — the draft would otherwise put the hidden
    /// slot back when applied.
    ///
    /// Returns:
    ///     Whether anything moved; the caller repaints. Full mode returns `false` at once.
    pub(crate) fn bound_lite_selection(&mut self) -> bool {
        let Some((sizes, sells)) = lite::lite_limits(self.layout.lite.as_ref()) else {
            return false;
        };
        let mut changed = false;
        for config in std::iter::once(&mut self.config).chain(self.preview.as_mut()) {
            for group in &mut config.groups {
                changed |= bound_trade_selection(&mut group.trade, sizes, sells);
            }
            for server in &mut config.servers {
                if let Some(trade) = server.trade.as_mut() {
                    changed |= bound_trade_selection(trade, sizes, sells);
                }
            }
        }
        if changed {
            self.config_dirty = true;
            // The toolbar, the hotkeys and every size reader key their repaint on this revision.
            self.order_size_rev = self.order_size_rev.wrapping_add(1);
        }
        changed
    }
}
