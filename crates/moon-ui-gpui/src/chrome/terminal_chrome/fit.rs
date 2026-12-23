//! Fit one header from its natural widths. No measurement depends on the previous frame.

use super::header_row::COMPACT_PAD;
use super::*;

/// One frame's visibility, shared with every popup whose anchor can disappear.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HeaderFit {
    pub(crate) stacked: bool,
    pub(crate) manual: bool,
    pub(crate) wordmark: bool,
    pub(crate) deltas: bool,
    pub(crate) ticker: bool,
    pub(crate) total: bool,
    pub(crate) clock: bool,
    pub(crate) balance: bool,
    pub(crate) badges: bool,
    pub(crate) quiet: bool,
}

/// Measure only passive faces, never an open popover or the changing strategy stretch.
/// Max content includes the actual theme's text shaping, padding, borders and glyph slots.
fn natural_width(
    id: &'static str,
    face: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let mut sample = h_flex()
        .id(id)
        .font_family(design::mono())
        .text_size(design::t_body(cx))
        .child(face)
        .into_any_element();
    sample
        .layout_as_root(
            size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
            window,
            cx,
        )
        .width
        .as_f32()
        .ceil()
}

/// Non-popup copies of the rigid faces, under an independent element ID. Measure MoonUI's
/// actual tags, pills and updater so a translation or theme change cannot stale the budget.
pub(in crate::chrome) fn fixed_faces(
    (mode, preset): (String, String),
    core: AnyElement,
    trade_emu: Option<bool>,
    state: &crate::update::UpdateState,
    width: f32,
    cx: &App,
) -> [Div; 2] {
    let p = MoonPalette::active(cx);
    let update = update_button::update_button_label(state).map(|label| {
        update_button::cluster(label, state, String::new(), p, cx, width, |_, _, _| {})
            .ml(design::ui_px(cx, design::CHROME_GAP))
    });
    let selectors = design::chrome_section(cx)
        .child(workspace_pill("header-workspace-mode-pill", mode, p, cx))
        .child(crate::chrome::lite::preset_trigger(
            preset, false, false, width, cx,
        ));
    let trading = h_flex()
        .flex_none()
        .child(header_brand(div(), false, p, cx))
        .child(
            design::chrome_section(cx)
                .child(core)
                .children(header_trade_mode_tag(trade_emu)),
        )
        .children(update);
    [selectors, trading]
}

/// Widths of the rigid sections, including both faces of the readouts that shorten.
/// Lite can reveal a hidden control, so keep its width even when it is off this frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeaderNeeds {
    pub(crate) selectors: f32,
    pub(crate) fixed: f32,
    pub(crate) manual: f32,
    pub(crate) gear: f32,
    pub(crate) market: f32,
    pub(crate) balance: [f32; 2],
    pub(crate) ticker: [f32; 2],
    pub(crate) clock: f32,
}

impl HeaderNeeds {
    /// Measure alternative faces separately so neither a clipped row nor the previous
    /// form can influence the next decision. Overview has no balance, even a placeholder.
    pub(in crate::chrome) fn measure(
        [selectors, fixed]: [Div; 2],
        market: Option<AnyElement>,
        balance: Option<Option<(BalanceState, f64, f64)>>,
        ticker: &Ticker,
        clock: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let p = MoonPalette::active(cx);
        // A preview can replace a flash that was keeping the gear on screen.
        let gear = if balance.is_some() {
            natural_width("measure-gear", gear_trigger().render(), window, cx)
        } else {
            0.
        };
        let balance = balance.map_or([0.; 2], |value| {
            let free = natural_width(
                "measure-free",
                balance_label(value, false, p, cx),
                window,
                cx,
            );
            let total = if value.is_some() {
                natural_width(
                    "measure-total",
                    balance_label(value, true, p, cx),
                    window,
                    cx,
                )
            } else {
                free
            };
            [free, total]
        });
        let price = natural_width(
            "measure-price",
            ticker_readout(ticker, false, p, cx),
            window,
            cx,
        );
        let deltas = if ticker.quote.is_some() {
            natural_width(
                "measure-deltas",
                ticker_readout(ticker, true, p, cx),
                window,
                cx,
            )
        } else {
            price
        };
        Self {
            selectors: natural_width("measure-selectors", selectors, window, cx),
            fixed: natural_width("measure-fixed", fixed, window, cx),
            manual: 0.,
            gear,
            market: market.map_or(0., |face| natural_width("measure-market", face, window, cx)),
            balance,
            ticker: [price, deltas],
            clock: clock.ceil(),
        }
    }

    /// Price only the controls requested by this view. The plane and frame buttons never yield.
    pub(crate) fn fit(self, width: f32, lite: &LiteView, cx: &App) -> HeaderFit {
        let gap = design::ui_value(cx, design::CHROME_GAP);
        let join = 1. + 2. * gap;
        let controls = if design::show_custom_window_controls() {
            design::ui_value(
                cx,
                MoonWindowFrame::main("header-frame", 0.)
                    .show_controls(true)
                    .controls_width(),
            )
        } else {
            0.
        };
        // Brand (with rule), selectors, rule, trading, stretch, edge. An update carries its
        // own gap in fixed. Reserve the platform inset even without custom window buttons.
        let gear = if self.gear > 0. && lite.shows(LiteControl::CoreGear) {
            self.gear + gap
        } else {
            0.
        };
        let manual = self.manual > 0. && lite.shows(LiteControl::ManualStrategy);
        let base = self.fixed
            + self.selectors
            + if manual { self.manual } else { 0. }
            + gear
            + controls
            + 5. * gap
            + 1.
            + design::ui_value(cx, design::titlebar_leading_inset() + design::HEADER_PAD_X);
        if design::header_stacked(cx, width) || base > width {
            return HeaderFit {
                stacked: true,
                // On the lower row there are two gaps and two insets, all compact.
                manual: manual
                    && self.fixed + gear + self.manual + 4. * design::ui_value(cx, COMPACT_PAD)
                        <= width,
                ..Default::default()
            };
        }
        let mut fit = HeaderFit {
            manual,
            wordmark: true,
            deltas: true,
            ticker: lite.shows(LiteControl::Ticker),
            total: true,
            clock: lite.shows(LiteControl::Clock),
            balance: self.balance[0] > 0. && lite.shows(LiteControl::Balance),
            badges: self.market > 0. && lite.shows(LiteControl::MarketBadge),
            quiet: lite.shows(LiteControl::Quiet),
            stacked: false,
        };
        let quiet = crate::chrome::quiet::header_quiet_width(cx).ceil();
        let needed = |fit: &HeaderFit| {
            let mut used = base;
            if fit.wordmark {
                used += design::header_wordmark_width(cx);
            }
            if fit.badges {
                used += self.market + gap;
            }
            if fit.balance {
                used += self.balance[usize::from(fit.total)] + join;
            }
            // Only neighbours get a rule. The frame follows the last readout by one gap.
            let mut between = if controls > 0. { gap } else { 0. };
            for (show, w) in [
                (fit.ticker, self.ticker[usize::from(fit.deltas)]),
                (fit.quiet, quiet),
                (fit.clock, self.clock),
            ] {
                if show {
                    used += between + w;
                    between = join;
                }
            }
            used
        };
        // The plane remains draggable. Drop deltas before the rate and never clip a
        // price into another plausible price. The free balance survives its total,
        // and the clock is the last ambient readout to go before account details.
        if needed(&fit) > width {
            fit.wordmark = false;
        }
        if needed(&fit) > width {
            fit.deltas = false;
        }
        if needed(&fit) > width {
            fit.ticker = false;
        }
        if needed(&fit) > width {
            fit.total = false;
        }
        if needed(&fit) > width {
            fit.clock = false;
        }
        if needed(&fit) > width {
            fit.balance = false;
        }
        if needed(&fit) > width {
            fit.badges = false;
            fit.quiet = false;
        }
        fit
    }
}
