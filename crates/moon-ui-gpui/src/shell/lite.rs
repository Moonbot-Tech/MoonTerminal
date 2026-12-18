//! Shell-side ownership of Lite mode: the "Controls display" popup's open state, the «Show»
//! action, and closing a popup whose trigger Lite just took off the screen.
//!
//! [`super::lite_popup`] renders the popup; `chrome::lite` owns the registry, the per-frame view
//! and the reveal channel; `backend::lite` owns the persisted configuration.

use gpui::*;
use moon_ui::MoonWindowExt as _;
use rust_i18n::t;

use super::Shell;
use crate::chrome::lite::{self, LiteControl, LitePreviewCtx, LiteView};
use crate::controls;

/// Whether «Show» can point at a control in this window right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    /// On screen (or will be for the flash).
    Drawable,
    /// Dropped by the window's width — the ticker or the clock on a narrow window.
    TooNarrow,
    /// Nothing to draw right now: a per-core readout in the Auto Overview, no core, no manual
    /// strategies.
    Absent,
}

impl Shell {
    /// Handle `MoonPopover::on_open_change` for the Lite gear.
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

    /// «Show»: close the popup and flash the real control, or say why it cannot be shown.
    ///
    /// A control Lite hides is drawn for the length of the flash and hidden again after. One the
    /// window's width has dropped cannot be drawn at all, and flashing nothing would leave the
    /// newcomer staring at an empty header — so they are told instead.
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
        // The Detects gear is drawn by the Detects panel, which may sit behind another tab: «?»
        // brings that panel to the front, the way the operator would before looking for the
        // gear. The same call answers whether this window's dock holds the panel at all — the
        // Auto workspace leaves panels out of the dock without detaching them.
        if control == LiteControl::DetectsGear
            && !self.dock.update(cx, |dock, dock_cx| {
                dock.activate_panel_by_name("Detects", window, dock_cx)
            })
        {
            window.push_notification(
                moon_ui::MoonNotification::warning(t!("lite.show_not_here").to_string())
                    .title(t!(control.label_key()).to_string()),
                cx,
            );
            return;
        }
        let width = f32::from(window.viewport_size().width);
        let note = match self.lite_presence(control, width, cx) {
            Presence::Drawable => {
                lite::start_reveal(control, window.window_handle(), cx);
                return;
            }
            Presence::TooNarrow => t!("lite.show_narrow"),
            Presence::Absent => t!("lite.show_absent"),
        };
        window.push_notification(
            moon_ui::MoonNotification::warning(note.to_string())
                .title(t!(control.label_key()).to_string()),
            cx,
        );
    }

    /// Whether `control` can be drawn in this window now.
    fn lite_presence(&self, control: LiteControl, width: f32, cx: &mut Context<Self>) -> Presence {
        // The width predicates the header itself applies (`design::window`).
        let fits = match control {
            LiteControl::Ticker => crate::design::ticker_visible(cx, width),
            LiteControl::Clock => crate::design::header_clock_visible(cx, width),
            _ => true,
        };
        if !fits {
            return Presence::TooNarrow;
        }
        // Everything else is drawable exactly when its builder has something to draw — the same
        // builder the preview calls, so «Show» and the preview cannot disagree.
        let (max_order, quote) = self.lite_max_order(cx);
        let ctx = LitePreviewCtx {
            group: &self.group,
            backend: &self.backend,
            shell: cx.entity(),
            size_input: &self.size_input,
            sell_input: &self.sell_input,
            search_input: &self.lite_search_preview,
            max_order,
            quote: &quote,
            p: moon_ui::MoonPalette::active(cx),
        };
        if control.preview(&ctx, cx).is_some() {
            Presence::Drawable
        } else {
            Presence::Absent
        }
    }

    /// React to a change on the Lite channel: repaint, and drive the flash when it is in this
    /// window.
    pub(super) fn on_lite_bus(&mut self, cx: &mut Context<Self>) {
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
    /// A popup is closed only on the EDGE where the configuration starts hiding its trigger — the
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
        let metric_control = metric.map(|metric| match metric {
            controls::TradeMetric::Lev => LiteControl::Leverage,
            controls::TradeMetric::Tp => LiteControl::TakeProfit,
            controls::TradeMetric::Sl => LiteControl::StopLoss,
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
                .filter(|control| lite::config_hides(b, *control))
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
                self.set_metric_popup_open(metric, false, window, cx);
                closed = true;
            }
        }
        closed
    }
}
