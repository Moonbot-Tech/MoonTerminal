//! Shell-side ownership of Lite mode: the "Controls display" popup's open state, the click on a
//! control's picture that shows where it is, and closing a popup whose trigger Lite just took off
//! the screen.
//!
//! [`super::lite_popup`] renders the popup; `chrome::lite` owns the registry, the per-frame view
//! and the reveal channel; `backend::lite` owns the persisted configuration.

use gpui::*;
use moon_ui::MoonWindowExt as _;
use rust_i18n::t;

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
    pub(crate) fn set_lite_settings_open(
        &mut self,
        open: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lite_settings_open == open {
            return;
        }
        self.lite_settings_open = open;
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

    /// The exchange MAX readout the toolbar shows now and its quote token, for the previews.
    ///
    /// Resolved through the same `TradeMetric::Lev.target` + `limits_for` pair the row uses (see
    /// `Render for Shell`), so the preview cannot state another cap.
    pub(super) fn lite_max_order(&self, cx: &App) -> (controls::MaxCeiling, String) {
        let target = controls::TradeMetric::Lev.target(self.backend.read(cx), &self.group);
        let (limits, quote) = self.limits_for(target.as_ref(), cx);
        (controls::MaxCeiling::of(limits), quote)
    }

    /// A click on a control's picture in the popup: close the popup and flash the real control, or
    /// say why it cannot be shown.
    ///
    /// A control Lite hides is drawn for the length of the flash and hidden again after. One the
    /// window's width has dropped cannot be drawn at all, and flashing nothing would leave the
    /// newcomer staring at an empty header — so they are told instead. The popup offers the click
    /// only on a picture it could draw, so a control with nothing to draw right now never gets
    /// here.
    ///
    /// Args:
    ///     control: The control to point at.
    ///     window: The window whose popup asked.
    ///     cx: Shell context.
    pub(crate) fn lite_show(
        &mut self,
        control: LiteControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_lite_settings_open(false, window, cx);
        // The Detects gear is drawn by the Detects panel, which may sit behind another tab: the
        // click brings that panel to the front, the way the operator would before looking for the
        // gear. The same call answers whether this window's dock holds the panel at all — the
        // Auto workspace leaves panels out of the dock without detaching them.
        if control == LiteControl::DetectsGear
            && !self.dock.update(cx, |dock, dock_cx| {
                dock.topology_by_name(dock_cx)
                    .panel_names()
                    .iter()
                    .find(|name| crate::persistence::panel_meta::base(name) == "Detects")
                    .is_some_and(|name| dock.activate_panel_by_name(name, window, dock_cx))
            })
        {
            window.push_notification(
                moon_ui::MoonNotification::warning(t!("lite.show_not_here").to_string())
                    .title(t!(control.label_key()).to_string()),
                cx,
            );
            return;
        }
        if control.section() != lite::LiteSection::Header {
            lite::start_reveal(control, window.window_handle(), cx);
            return;
        }
        let width = f32::from(window.viewport_size().width);
        // A reveal replaces any earlier flash and may add a previously hidden control.
        let mut preview = LiteView::for_group(&self.backend.read(cx).layout, &self.group);
        preview.pin(control);
        if self.core_settings_open {
            preview.pin(LiteControl::CoreGear);
        }
        if self.strat_slots_open || self.strat_slot_menu.is_some() {
            preview.pin(LiteControl::ManualStrategy);
        }
        if self.header_market_open {
            preview.pin(LiteControl::MarketBadge);
        }
        if self.quiet_settings_open {
            preview.pin(LiteControl::Quiet);
        }
        if self
            .header_needs
            .is_some_and(|needs| control.fits(&needs.fit(width, &preview, cx)))
        {
            lite::start_reveal(control, window.window_handle(), cx);
            return;
        }
        window.push_notification(
            moon_ui::MoonNotification::warning(t!("lite.show_narrow").to_string())
                .title(t!(control.label_key()).to_string()),
            cx,
        );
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
    /// Close a popup when the configuration starts hiding its trigger — the
    /// operator unticks it while it is open, or switches to Lite with it open. A popup's own
    /// `on_open_change` is the only other thing that closes it, and a trigger that is about to stop
    /// rendering cannot fire it. Removing the trigger while focus is inside its popover strands
    /// focus (see the Overview note in `Render for Shell`), so the caller blurs when this answers
    /// `true`.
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
            (LiteControl::WorkspaceMode, self.header_workspace_mode_open),
            (LiteControl::MarketBadge, self.header_market_open),
        ];
        // Which popup-owning controls the configuration hides now, and which of them it did not
        // hide last frame — the edge that closes.
        let hidden = {
            let b = self.backend.read(cx);
            open.iter()
                .map(|(control, _)| *control)
                .chain(metric_control)
                .filter(|control| lite::config_hides(b, &self.group, *control))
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
                LiteControl::WorkspaceMode => self.header_workspace_mode_open = false,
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
