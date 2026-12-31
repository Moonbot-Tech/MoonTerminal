//! Preset picker and control popover ownership. A change to the installed rows dismisses
//! a popup whose trigger has just disappeared and wakes the same views as a reveal.

use gpui::*;

use super::Shell;
use crate::chrome::lite::{self, LiteControl, LiteView};
use crate::controls;

impl Shell {
    /// Handle `MoonPopover::on_open_change` for the header's preset selector.
    ///
    /// Args:
    ///     open: Requested open state.
    ///     _window: Window owning the popup (no editors to seed).
    ///     cx: Shell context used to repaint.
    pub(crate) fn set_preset_picker_open(
        &mut self,
        open: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preset_picker_open == open {
            return;
        }
        self.preset_picker_open = open;
        self.picker.close_editor();
        if open && self.backend.read(cx).presets.highlight_picker {
            self.backend.update(cx, |b, _| {
                if b.presets_writable {
                    b.presets.highlight_picker = false;
                    b.presets_dirty = true;
                }
            });
        }
        cx.notify();
    }

    /// React to a change on the Lite channel: repaint, and drive the flash when it is in this
    /// window.
    pub(super) fn on_lite_bus(&mut self, cx: &mut Context<Self>) {
        self.picker.invalidate();
        cx.notify();
        if lite::reveal_in(self.window_handle, cx).is_some() {
            lite::arm_reveal_repaint(self, cx, |shell| &mut shell.lite_reveal_armed);
        }
    }

    /// Settle the header and toolbar popups against Lite for this frame.
    ///
    /// An open popup keeps its trigger drawn ([`LiteView::pin`]): the popover is anchored to it,
    /// and a popup can open with its trigger hidden — core settings from a chart's filter line or
    /// a coin menu's «places» (`drain_core_settings_goto`, which runs just before this), any popup
    /// from a click on a flashing control. The trigger hides again once the popup closes.
    ///
    /// Close a popup when the newly installed rows hide its trigger. A disappearing
    /// trigger cannot fire `on_open_change` and would strand focus inside its popover,
    /// so the caller blurs when this returns `true`.
    ///
    /// Returns:
    ///     Whether a popup was closed.
    pub(super) fn reconcile_lite_hidden_popups(
        &mut self,
        lite: &mut LiteView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let metric = self.open_metric_popup.as_ref().map(|open| open.metric);
        // The stop loss is never hidden, so its popup has nothing to reconcile.
        let metric_control = metric.and_then(|metric| match metric {
            controls::TradeMetric::Lev => Some(LiteControl::Leverage),
            controls::TradeMetric::Tp => Some(LiteControl::TakeProfit),
            controls::TradeMetric::Sl => None,
        });
        let open = [
            (LiteControl::Quiet, self.quiet_settings_open),
            (LiteControl::CoreGear, self.core_settings_open),
            (
                LiteControl::ManualStrategy,
                self.strat_slots_open || self.strat_slot_menu.is_some(),
            ),
            (LiteControl::MarketBadge, self.header_market_open),
        ];
        // Which popup-owning controls the configuration hides now, and which of them it did not
        // hide last frame — the edge that closes.
        let hidden = {
            let rows = self.backend.read(cx).bars(&self.group);
            open.iter()
                .map(|(control, _)| *control)
                .chain(metric_control)
                .filter(|control| !rows.shows(*control))
                .fold(0u64, |mask, control| mask | control.bit())
        };
        let newly_hidden =
            hidden & !std::mem::replace(&mut self.lite_hidden_popup_controls, hidden);
        let mut closed = false;
        for (control, is_open) in open {
            if !is_open {
                continue;
            }
            if newly_hidden & control.bit() == 0 {
                lite.pin(control);
                continue;
            }
            match control {
                // Through the setter: closing commits what was typed into the time fields.
                LiteControl::Quiet => self.set_quiet_settings_open(false, window, cx),
                LiteControl::CoreGear => self.set_core_settings_open(false, window, cx),
                LiteControl::ManualStrategy => self.set_strat_slots_open(false),
                _ => self.header_market_open = false,
            }
            closed = true;
        }
        if let (Some(metric), Some(control)) = (metric, metric_control) {
            if newly_hidden & control.bit() == 0 {
                lite.pin(control);
            } else {
                self.set_metric_popup_open(metric, false, None, window, cx);
                closed = true;
            }
        }
        closed
    }
}
