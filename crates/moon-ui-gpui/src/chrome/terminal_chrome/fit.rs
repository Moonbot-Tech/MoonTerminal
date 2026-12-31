//! Fit one header from its natural widths. No measurement depends on the previous frame.

use super::header_row::COMPACT_PAD;
use super::*;
use moon_core::config::presets::edit::scale::ScaleRoom;
use moon_core::config::presets::sections::bars::controls;

/// One frame's original fit ladder for a window without a stored row.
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

/// The custom frame owns a trailing gap only when it draws the window controls.
pub(super) fn window_controls_width(cx: &App) -> f32 {
    if design::show_custom_window_controls() {
        design::ui_value(
            cx,
            MoonWindowFrame::main("header-frame", 0.)
                .show_controls(true)
                .controls_width(),
        )
    } else {
        0.
    }
}

impl HeaderFit {
    /// The original title bar lines up the picker with the end of the ticker before the
    /// readouts are rounded for paint. A visiting ticker instead uses its own painted corner.
    pub(super) fn ticker_corner(self, width: f32, clock: f32, cx: &App) -> Point<Pixels> {
        let gap = design::ui_value(cx, design::CHROME_GAP);
        let controls = window_controls_width(cx);
        let mut right = design::ui_value(cx, design::HEADER_PAD_X);
        if controls > 0. {
            right += gap + controls;
        }
        let divider = gap * 2. + 1.;
        if self.clock {
            right += divider + clock;
        }
        if self.quiet {
            right += divider + crate::chrome::quiet::header_quiet_width(cx);
        }
        point(px(width - right), design::header_height_px(cx))
    }
}

/// Measure only passive faces, never an open popover or the changing strategy stretch.
/// Max content includes the actual theme's text shaping, padding, borders and glyph slots.
pub(super) fn natural_width(
    id: &'static str,
    face: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    #[cfg(test)]
    crate::chrome::tests::record::measurement(id);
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

/// The labeled faces are shared by both arrangements. The compact lower row
/// reduces the gap between trading controls and the gap to the updater.
pub(in crate::chrome) struct FixedFaces {
    selectors: Div,
    brand: Div,
    trading: Div,
    update: Option<Div>,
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
) -> FixedFaces {
    let p = MoonPalette::active(cx);
    let update = update_button::update_button_label(state).map(|label| {
        update_button::cluster(label, state, String::new(), p, cx, width, |_, _, _| {})
    });
    let selectors = design::chrome_section(cx)
        .child(workspace_pill("header-workspace-mode-pill", mode, p, cx))
        .child(crate::chrome::lite::preset_trigger(
            preset, false, false, width, cx,
        ));
    let trading = design::chrome_section(cx)
        .child(core)
        .children(header_trade_mode_tag(trade_emu));
    FixedFaces {
        selectors,
        brand: header_brand(div(), false, p, cx),
        trading,
        update,
    }
}

impl FixedFaces {
    /// Apply the row's actual padding before measuring its passive controls.
    fn widths(self, gap: f32, window: &mut Window, cx: &mut App) -> [f32; 2] {
        let gap = design::ui_px(cx, gap);
        let fixed = h_flex()
            .flex_none()
            .child(self.brand)
            .child(self.trading.gap(gap))
            .children(self.update.map(|button| button.ml(gap)));
        [
            natural_width("measure-selectors", self.selectors, window, cx),
            natural_width("measure-fixed", fixed, window, cx),
        ]
    }
}

/// Only the gear is independent of both compact captions and the updater.
fn gear_width(scoped: bool, window: &mut Window, cx: &mut App) -> f32 {
    if scoped {
        natural_width("measure-gear", gear_trigger().render(), window, cx)
    } else {
        0.
    }
}

/// The ordered header can trade its core, size and stop faces with the toolbar.
/// Only the core and updater need another measurement at each candidate viewport.
#[derive(PartialEq)]
struct OrderedMinimum {
    core: bool,
    fixed: f32,
}

impl OrderedMinimum {
    /// Reserve one face per mandatory action, matching the widest strip rule of the row.
    fn read(
        lite: &LiteView,
        group: &str,
        backend: &Entity<Backend>,
        window: AnyWindowHandle,
        cx: &App,
    ) -> Option<Self> {
        if lite.is_native(&BarId::Header) {
            return None;
        }
        let items = lite.row(&BarId::Header);
        let gap = design::ui_value(cx, design::CHROME_GAP);
        let visitors = placements::RowControls::default();
        let mut fixed = 0.;
        let mut core = false;
        let mut required = std::collections::HashSet::from(controls::REQUIRED);
        let sizes = placements::reserved_index(
            controls::SIZES,
            items.iter().map(|item| (item.key(), item.count())),
        );
        let mut more = false;
        for (index, item) in items.iter().enumerate().filter(|(_, item)| item.shown()) {
            let key = item.key();
            if controls::PINNED.contains(&key) {
                continue;
            }
            if (key == controls::SIZES && sizes != Some(index)) || !required.remove(key) {
                more = true;
            } else if key == controls::CORE {
                core = true;
            } else if let Some(width) =
                visitors.fixed_width(item, &BarId::Header, group, window, backend, cx)
            {
                fixed += width + gap;
            }
        }
        if more {
            fixed += design::glyph_btn_w(cx).ceil() + gap;
        }
        Some(Self { core, fixed })
    }

    /// The compact header has one gap per control plus the brand and four outer gaps.
    fn widths(
        &self,
        faces: FixedFaces,
        core: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> [f32; 2] {
        let gap = design::ui_value(cx, design::CHROME_GAP);
        let mut fixed = self.fixed + natural_width("measure-mark", faces.brand, window, cx);
        if self.core {
            fixed += natural_width("measure-core", core, window, cx) + gap;
        }
        if let Some(update) = faces.update {
            fixed += natural_width("measure-update", update, window, cx) + gap;
        }
        [
            natural_width("measure-selectors", faces.selectors, window, cx),
            fixed,
        ]
    }
}

/// All inputs to a candidate layout. A click can check them outside a drawing pass,
/// where GPUI cannot lay out another view. Store only the visible core, not its menu.
#[derive(PartialEq)]
pub(crate) struct ScaleProbe {
    room: ScaleRoom,
    mode: String,
    preset: String,
    core: CoreFace,
    ordered: Option<OrderedMinimum>,
    trade_emu: Option<bool>,
    gear: bool,
    update: crate::update::UpdateState,
    locale: String,
    fonts: [u64; 2],
}

impl ScaleProbe {
    /// Resolve scope and captions again at Done. A resize, a new target or a translation
    /// change can make the last measurement obsolete even at the same requested zoom.
    pub(crate) fn new(
        room: ScaleRoom,
        (backend, window): (&Entity<Backend>, AnyWindowHandle),
        group: &str,
        name: &str,
        update: crate::update::UpdateState,
        lite: &LiteView,
        cx: &App,
    ) -> Self {
        let b = backend.read(cx);
        let (overview, scoped_core) = header_scope(b, group);
        let (_, trade_emu) = scoped_readouts(b, scoped_core);
        let ordered = OrderedMinimum::read(lite, group, backend, window, cx);
        Self {
            room,
            mode: mode_label(b.workspace_mode(group)),
            preset: name.to_owned(),
            core: CoreSelector::read(b, group, MoonPalette::active(cx)).face,
            trade_emu,
            gear: ordered.is_none() && !overview && lite.shows(LiteControl::CoreGear),
            ordered,
            update,
            locale: rust_i18n::locale().to_string(),
            fonts: [false, true]
                .map(|mono| design::text_metrics_key_zoomed(cx, design::BODY_TEXT, 500., mono)),
        }
    }

    /// The current header cannot price the next scale. Names shorten and the updater
    /// loses its caption as the content viewport contracts, even on a single drag.
    pub(crate) fn measure(&self, window: &mut Window, cx: &mut App) -> Option<u16> {
        let p = MoonPalette::active(cx);
        let gear = gear_width(self.gear, window, cx);
        self.room.largest_with_header(|width| {
            let faces = fixed_faces(
                (self.mode.clone(), self.preset.clone()),
                self.core.render(width, p, cx),
                self.trade_emu,
                &self.update,
                width,
                cx,
            );
            let widths = if let Some(ordered) = &self.ordered {
                ordered.widths(faces, self.core.render(width, p, cx), window, cx)
            } else {
                faces.widths(COMPACT_PAD, window, cx)
            };
            HeaderNeeds::minimum_width(widths, gear, self.ordered.is_some(), cx)
        })
    }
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
    /// Only the unedited header used the unrounded ambient widths as a popup inset.
    pub(crate) ticker_corner: Option<Point<Pixels>>,
}

impl HeaderNeeds {
    /// Measure alternative faces separately so neither a clipped row nor the previous
    /// form can influence the next decision. Overview has no balance, even a placeholder.
    pub(in crate::chrome) fn measure(
        faces: FixedFaces,
        market: Option<AnyElement>,
        balance: Option<Option<(BalanceState, f64, f64)>>,
        ticker: &Ticker,
        clock: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        // A preview can replace a flash that was keeping the gear on screen.
        let gear = gear_width(balance.is_some(), window, cx);
        let balance = Self::balance_widths(balance, window, cx);
        let ticker = Self::ticker_widths(ticker, window, cx);
        let [selectors, fixed] = faces.widths(design::CHROME_GAP, window, cx);
        Self {
            selectors,
            fixed,
            manual: 0.,
            gear,
            market: market.map_or(0., |face| natural_width("measure-market", face, window, cx)),
            balance,
            ticker,
            clock: clock.ceil(),
            ticker_corner: None,
        }
    }

    /// Measure free and total together only when their text can change.
    pub(super) fn balance_widths(
        balance: Option<Option<(BalanceState, f64, f64)>>,
        window: &mut Window,
        cx: &mut App,
    ) -> [f32; 2] {
        let p = MoonPalette::active(cx);
        balance.map_or([0.; 2], |value| {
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
        })
    }

    /// The shorter and longer quote share the very same feed read.
    pub(super) fn ticker_widths(ticker: &Ticker, window: &mut Window, cx: &mut App) -> [f32; 2] {
        let p = MoonPalette::active(cx);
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
        [price, deltas]
    }

    /// Charge the gear only when the addressed scope and this Lite policy draw it.
    fn visible_gear(gear: f32, shown: bool, gap: f32) -> f32 {
        if gear > 0. && shown { gear + gap } else { 0. }
    }

    /// Both compact rows must fit. Each has two gaps and two insets, except for the
    /// native leading inset on the macOS title row. The manual strategy may collapse.
    fn minimum_width([selectors, fixed]: [f32; 2], gear: f32, ordered: bool, cx: &App) -> f32 {
        let pad = design::ui_value(cx, COMPACT_PAD);
        let leading = if cfg!(target_os = "macos") {
            design::ui_value(cx, design::titlebar_leading_inset())
        } else {
            pad
        };
        let top = selectors + window_controls_width(cx) + leading + 3. * pad;
        let gap = design::ui_value(cx, header_row::lower_gap(ordered));
        top.max(fixed + Self::visible_gear(gear, true, gap) + 4. * gap)
    }

    /// Price only the controls requested by this view. The plane and frame buttons never yield.
    pub(crate) fn fit(self, width: f32, lite: &LiteView, cx: &App) -> HeaderFit {
        let gap = design::ui_value(cx, design::CHROME_GAP);
        let join = 1. + 2. * gap;
        let controls = window_controls_width(cx);
        // Brand (with rule), selectors, rule, trading, stretch, edge. An update carries its
        // own gap in fixed. Reserve the platform inset even without custom window buttons.
        let gear = Self::visible_gear(self.gear, lite.shows(LiteControl::CoreGear), gap);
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
