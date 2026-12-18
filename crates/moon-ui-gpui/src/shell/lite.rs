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
    /// A dock panel that is not in this window's dock: detached into its own window, or left out
    /// of the Auto workspace's layout.
    ElsewhereWindow,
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
        let width = f32::from(window.viewport_size().width);
        let note = match self.lite_presence(control, width, cx) {
            Presence::Drawable => {
                lite::start_reveal(control, window.window_handle(), &self.group, cx);
                return;
            }
            Presence::TooNarrow => t!("lite.show_narrow"),
            Presence::Absent => t!("lite.show_absent"),
            Presence::ElsewhereWindow => t!("lite.show_elsewhere"),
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
        // The Detects gear lives inside the Detects panel: hidden with its tab, it has no face to
        // flash, whatever the gear's own tick says.
        if control == LiteControl::DetectsGear
            && !lite::dock_panel_shown(self.backend.read(cx), "Detects", &self.group, cx)
        {
            return Presence::Absent;
        }
        let panel = match control {
            LiteControl::DetectsGear => Some("Detects"),
            _ => control.dock_panel_name(),
        };
        // A dock tab (or the gear, through its panel) can be pointed at exactly when this window's dock holds it. Read from the
        // live topology rather than from the detached list, because the Auto workspace also
        // leaves panels out of the dock without detaching them.
        if let Some(name) = panel {
            let docked = self
                .dock
                .read(cx)
                .topology_by_name(cx)
                .panel_names()
                .iter()
                .any(|n| n == name);
            return if docked {
                Presence::Drawable
            } else {
                Presence::ElsewhereWindow
            };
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

    /// Close every popup whose trigger this frame does not draw.
    ///
    /// A popup's own `on_open_change` is the only thing that closes it, and a trigger that is not
    /// rendered cannot fire it: left alone, the popup would spring back open the next time Lite
    /// draws its trigger (a «Show» flash, switching to Full). Removing the trigger while focus is
    /// inside its popover also strands focus (see the Overview note in `Render for Shell`), so the
    /// caller blurs when this answers `true`.
    ///
    /// Returns:
    ///     Whether a popup was closed.
    pub(super) fn reconcile_lite_hidden_popups(
        &mut self,
        lite: &LiteView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut closed = false;
        if self.quiet_settings_open && !lite.shows(LiteControl::Quiet) {
            // Through the setter: closing commits what was typed into the time fields.
            self.set_quiet_settings_open(false, window, cx);
            closed = true;
        }
        if self.core_settings_open && !lite.shows(LiteControl::CoreGear) {
            self.set_core_settings_open(false, window, cx);
            closed = true;
        }
        if (self.strat_slots_open || self.strat_slot_menu.is_some())
            && !lite.shows(LiteControl::ManualStrategy)
        {
            self.set_strat_slots_open(false);
            closed = true;
        }
        if self.header_workspace_mode_open && !lite.shows(LiteControl::WorkspaceMode) {
            self.header_workspace_mode_open = false;
            closed = true;
        }
        if self.header_market_open && !lite.shows(LiteControl::MarketBadge) {
            self.header_market_open = false;
            closed = true;
        }
        if let Some(metric) = self.open_metric_popup.as_ref().map(|open| open.metric) {
            let control = match metric {
                controls::TradeMetric::Lev => LiteControl::Leverage,
                controls::TradeMetric::Tp => LiteControl::TakeProfit,
                controls::TradeMetric::Sl => LiteControl::StopLoss,
            };
            if !lite.shows(control) {
                self.set_metric_popup_open(metric, false, window, cx);
                closed = true;
            }
        }
        closed
    }
}
