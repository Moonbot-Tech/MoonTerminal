//! Row fitting: launcher widths, the label ladder and the overflow fold.

use super::*;

/// Manual numbers and their captions share this weight and font.
pub(super) fn caption_width(cx: &App, label: &str) -> f32 {
    design::ui_text_width_zoomed(cx, label, design::BODY_TEXT, 400.0, true)
}

impl Captions {
    /// Measure fixed captions once for all gap searches and tail omissions.
    pub(super) fn measure(cx: &App, launchers: [f32; 4], maximum: &str) -> Self {
        Self {
            launchers,
            max_order: maximum.to_owned().into(),
            max_width: caption_width(cx, maximum),
            size: caption_width(cx, &size_caption_text()),
            unit: caption_width(cx, SIZE_UNIT),
            sell: caption_width(cx, SELL_CAPTION),
            live: live_button_width(cx),
            stop: sl_toggle_width(cx),
        }
    }

    /// The four trailing launchers use the proportional control font.
    pub(super) fn translated(cx: &App) -> Self {
        let labels = [
            t!("toolbar.screener"),
            t!("toolbar.analytics"),
            t!("toolbar.strategies"),
            t!("shell.settings_btn"),
        ];
        Self::measure(
            cx,
            labels.map(|label| launcher_label_width(cx, &label)),
            &t!("toolbar.max_order_short"),
        )
    }

    /// Each window can have its own text scale and theme. A retained value is
    /// valid only for the current typography and language.
    pub(super) fn for_window(window: &mut Window, cx: &mut App) -> Self {
        let style = crate::chrome::MeasureStyle::read(window, cx);
        let cached = window.use_keyed_state("toolbar-caption-widths", cx, |_, _| None);
        cached.update(
            cx,
            |last: &mut Option<(crate::chrome::MeasureStyle, Self)>, cx| {
                if let Some((previous, widths)) = last
                    && previous == &style
                {
                    return widths.clone();
                }
                let widths = Self::translated(cx);
                *last = Some((style, widths.clone()));
                widths
            },
        )
    }
}

/// Measure one complete localized launcher button at control-tier geometry.
///
/// The label is measured AND rendered in [`design::ui_font`]: it is a control caption, and the two
/// sections that host labeled launchers set that family so `MoonButton`'s text segment inherits it
/// (the segment pins a family only when its own `mono` flag is set). Measuring in the other family
/// would budget the whole trailing cluster wrongly at every `row_fit` shedding threshold. MoonUI
/// gives this size zero native padding so icon-only targets stay square; labeled launchers add
/// [`TOOLBAR_LAUNCHER_PAD_X`] on each side via `MoonButton::padding_x`. The reserved width is the
/// leading icon plus its control-tier gap ([`design::action_icon_reservation`]), both insets, and
/// the two border pixels. The button is never allowed to become narrower than
/// [`design::glyph_btn_w`].
///
/// Args:
///     cx: Application context supplying active font and UI scales.
///     label: Localized launcher label rendered by the button.
///
/// Returns:
///     Full icon-plus-label width in logical pixels.
pub(super) fn launcher_label_width(cx: &App, label: &str) -> f32 {
    #[cfg(test)]
    crate::chrome::tests::record::measurement("launcher");
    // The UI family, not the monospaced one: a launcher label is a control caption and its
    // buttons render it in `design::ui_font()` (the two sections that host them set it). This
    // measurement sizes the button the label is drawn in, so the two must name the same family --
    // measure mono, draw proportional, and the whole trailing cluster is budgeted too wide.
    let text = design::ui_text_width_zoomed(
        cx,
        label,
        design::BODY_TEXT,
        TOOLBAR_LAUNCHER_TEXT_WEIGHT,
        false,
    );
    let chrome = design::action_icon_reservation(cx)
        + design::ui_value(cx, TOOLBAR_LAUNCHER_PAD_X) * 2.0
        + TOOLBAR_LAUNCHER_BORDER_W;
    (text + chrome).max(design::glyph_btn_w(cx))
}

/// Width of the SL toggle (track + gap + "SL" label) at the density-default tier.
///
/// The label is measured in the mono family because `sl_toggle` sets no `.mono()` and `MoonToggle`
/// defaults `mono: true`.
///
/// Args:
///     cx: Application context supplying the active density tier.
///
/// Returns:
///     Toggle width in logical pixels.
pub(super) fn sl_toggle_width(cx: &App) -> f32 {
    let m = MoonToggleSize::density_default(&MoonTheme::active_tokens(cx)).reference_metrics();
    design::ui_value(cx, m.track_width + m.gap)
        + design::ui_text_width_zoomed(cx, "SL", m.font_size, m.label_weight, true)
}

/// Width of the Live / Pause button: [`LIVE_W`], or what the longer of its two labels needs.
///
/// Sized by BOTH labels, so the button keeps its width when it is switched. The labels are
/// measured in the mono family the toolbar inherits from the shell root, each segment rounded up as
/// layout rounds it.
///
/// Args:
///     cx: Application context supplying the active font and UI scales.
///
/// Returns:
///     Logical width shared by the native row, its budget and placed Live or Pause buttons.
pub(super) fn live_button_width(cx: &App) -> f32 {
    let label = [t!("toolbar.live"), t!("toolbar.pause")]
        .iter()
        .map(|label| design::ui_text_width_zoomed(cx, label, design::BODY_TEXT, 500.0, true).ceil())
        .fold(0.0, f32::max);
    let dot = design::ui_text_width_zoomed(cx, "●", LIVE_DOT_FONT, 700.0, true).ceil();
    let need = dot + label + design::ui_value(cx, LIVE_CHROME_W) + LIVE_BORDER_W;
    design::font_w(cx, LIVE_W).max(need.ceil())
}

/// Width of the unlabeled own-trade toggle track at the density-default tier.
///
/// Args:
///     cx: Application context supplying the active density tier.
///
/// Returns:
///     Track width in logical pixels.
pub(super) fn own_trade_toggle_width(cx: &App) -> f32 {
    let m = MoonToggleSize::density_default(&MoonTheme::active_tokens(cx)).reference_metrics();
    design::ui_value(cx, m.track_width)
}

/// Resolve the cumulative label ladder without any rendering or theme dependency.
///
/// Each threshold adds exactly the next label that survives when the toolbar grows. Inclusive
/// comparisons make a label visible at the exact pixel where its complete width first fits.
///
/// Args:
///     available: Toolbar width available to the complete row.
///     widths: Icon-only base and incremental optional-label widths.
///
/// Returns:
///     Visibility flags for the eight ordered ladder rungs.
pub(super) fn label_ladder(available: f32, widths: LabelWidths) -> LabelLadder {
    let size_unit = widths.icon_only + widths.size_unit;
    let size_noun = size_unit + widths.size_noun;
    let settings = size_noun + widths.settings;
    let strategies = settings + widths.strategies;
    let analytics = strategies + widths.analytics;
    let sell = analytics + widths.sell;
    let max_order_caption = sell + widths.max_order_caption;
    let screener = max_order_caption + widths.screener;

    LabelLadder {
        size_unit: available >= size_unit,
        size_noun: available >= size_noun,
        settings: available >= settings,
        strategies: available >= strategies,
        analytics: available >= analytics,
        sell: available >= sell,
        max_order_caption: available >= max_order_caption,
        screener: available >= screener,
    }
}

/// Resolve the overflow fold without any rendering or theme dependency.
///
/// The label ladder runs first and sheds labels only; once even the icon-only row outgrows
/// `available`, launchers fold one by one in [`LAUNCHER_FOLD_ORDER`] until the row, now carrying
/// the always-visible overflow button, fits. Nothing folds while the icon-only row fits, so the
/// overflow button exists only when something is in it. If every launcher is folded and the row
/// still does not fit, the fold stops there — trading controls are not folded into the menu —
/// and `pinned` is set. [`resolve_row`] reads that flag, tightens the row, and may omit whole tail
/// controls before the button is laid over the row.
///
/// Args:
///     available: Toolbar width available to the complete row.
///     widths: Icon-only row width and per-button launcher and overflow costs.
///
/// Returns:
///     The folded launcher count, the resulting budgeted row width and whether the overflow
///     button must pin itself to the right edge.
///
/// This is the Full-mode form, every launcher taking part, kept for the fold tests; the row calls
/// [`launcher_fold_among`] with Lite's choice.
#[cfg(test)]
pub(super) fn launcher_fold(available: f32, widths: LauncherFoldWidths) -> LauncherFold {
    launcher_fold_among(available, widths, [true; 5])
}

/// [`launcher_fold`] over only the launchers Lite draws; `widths.icon_only` must already budget
/// exactly those.
///
/// A launcher Lite hides is neither on the row nor in the overflow menu, so it never takes a fold
/// rung: the fold eats the VISIBLE launchers in [`LAUNCHER_FOLD_ORDER`].
///
/// Args:
///     available: Toolbar width available to the complete row.
///     widths: Icon-only row width and per-button launcher and overflow costs.
///     visible: Which launchers take part, by fold rung.
///
/// Returns:
///     The fold, carrying `visible` so [`LauncherFold::shows`] can answer for hidden ones too.
pub(super) fn launcher_fold_among(
    available: f32,
    widths: LauncherFoldWidths,
    visible: [bool; 5],
) -> LauncherFold {
    if available >= widths.icon_only {
        return LauncherFold {
            folded: 0,
            visible,
            width: widths.icon_only,
            pinned: false,
        };
    }
    let candidates = visible.iter().filter(|&&v| v).count();
    // The Settings section never empties: the overflow button takes its place.
    let emptied = |folded: usize| {
        let fold = LauncherFold {
            folded,
            visible,
            width: 0.0,
            pinned: false,
        };
        [
            [Launcher::ProfitMonitor, Launcher::Screener],
            [Launcher::Strategies, Launcher::Analytics],
        ]
        .iter()
        .filter(|pair| {
            pair.iter().any(|l| visible[l.rung()]) && !pair.iter().any(|&l| fold.shows(l))
        })
        .count()
    };
    let width_at = |folded: usize| {
        widths.icon_only - widths.launcher * folded as f32 + widths.overflow
            - widths.section * emptied(folded) as f32
    };
    let folded = (1..=candidates)
        .find(|&folded| available >= width_at(folded))
        .unwrap_or(candidates);
    // Nothing to fold (Lite hides every launcher): no overflow button, so its cost is not taken.
    let width = if folded == 0 {
        widths.icon_only
    } else {
        width_at(folded)
    };
    LauncherFold {
        folded,
        visible,
        width,
        pinned: available < width,
    }
}

/// Whole trading controls left off the tail of a row that still does not fit.
///
/// Omission order, first to last: Live, sell cells from the right, TP, the SL value, the SL
/// toggle, the MAX value, Lev, size cells from the right, then the own-trade switch. A later flag
/// is set only after every earlier control is already gone, so the row never hides a control
/// while a control to its right is still drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TailHide {
    /// Live / Pause is omitted.
    pub(super) live: bool,
    /// How many sell cells are omitted from the right of the drawn prefix.
    pub(super) sell_drop: usize,
    /// The take-profit button is omitted.
    pub(super) tp: bool,
    /// The stop-loss value button is omitted.
    pub(super) sl: bool,
    /// The stop-loss toggle is omitted.
    pub(super) sl_toggle: bool,
    /// The MAX readout and its caption are omitted. Lev may still be drawn.
    pub(super) max: bool,
    /// The leverage button is omitted, and MAX with it.
    pub(super) lev: bool,
    /// How many optional size cells are outside the visible prefix.
    pub(super) size_drop: usize,
    /// The own-trade switch is omitted.
    pub(super) own: bool,
}

impl TailHide {
    /// Preserve both stop controls at the preset's own scale. The caller has already
    /// taken the required size buttons out of the number available for omission.
    fn omit_optional(self, shape: RowShape, removable_sizes: usize, sell_n: usize) -> Option<Self> {
        let reserved = Self {
            sl: true,
            sl_toggle: true,
            ..self
        };
        let next = reserved.omit_next(shape, removable_sizes, sell_n)?;
        Some(Self {
            sl: false,
            sl_toggle: false,
            ..next
        })
    }

    /// Nothing omitted.
    ///
    /// Returns:
    ///     A hide set that draws every control the shape asks for.
    pub(super) fn none() -> Self {
        Self::default()
    }

    /// Omit the next whole control from the tail, or report that nothing drawn remains.
    ///
    /// Args:
    ///     shape: Which controls Lite draws before any tail omission.
    ///     size_n: How many size buttons are optional in this layout.
    ///     sell_n: How many sell cells Lite draws before omission.
    ///
    /// Returns:
    ///     The hide set with one more tail control omitted, or `None` when the tail is empty.
    pub(super) fn omit_next(self, shape: RowShape, size_n: usize, sell_n: usize) -> Option<Self> {
        let mut next = self;
        if shape.live && !self.live {
            next.live = true;
            return Some(next);
        }
        if shape.sells && self.sell_drop < sell_n {
            next.sell_drop += 1;
            return Some(next);
        }
        if shape.take_profit && !self.tp {
            next.tp = true;
            return Some(next);
        }
        if !self.sl {
            next.sl = true;
            return Some(next);
        }
        if !self.sl_toggle {
            next.sl_toggle = true;
            return Some(next);
        }
        if shape.leverage && !self.max {
            next.max = true;
            return Some(next);
        }
        if shape.leverage && !self.lev {
            next.lev = true;
            return Some(next);
        }
        if self.size_drop < size_n {
            next.size_drop += 1;
            return Some(next);
        }
        if shape.own_trade && !self.own {
            next.own = true;
            return Some(next);
        }
        None
    }
}

/// One divider per visible section, and one internal gap per pair. Each section
/// and its rule add two root gaps around the spacer. Own and size have no rule.
pub(super) fn gap_counts(shape: RowShape, hide: TailHide, size: bool) -> (f32, f32, f32) {
    let sections: [usize; 7] = [
        usize::from(shape.leverage) + usize::from(shape.leverage && !hide.max),
        usize::from(!hide.sl) + usize::from(!hide.sl_toggle),
        usize::from(shape.take_profit) + usize::from(shape.sells),
        usize::from(shape.live),
        shape.drawn([Launcher::ProfitMonitor, Launcher::Screener]),
        shape.drawn([Launcher::Strategies, Launcher::Analytics]),
        usize::from(shape.shows(Launcher::Settings)),
    ];
    let rules = sections.iter().filter(|&&n| n > 0).count();
    let root = 2 * rules + usize::from(shape.own_trade) + usize::from(size);
    let inner = sections.iter().filter(|&&n| n == 2).count();
    (rules as f32, root as f32, inner as f32)
}

/// Gap and tail-omission inputs of one [`row_fit`] call.
pub(super) struct RowBudget {
    /// Design-unit gap between the row's root children.
    pub(super) rule_gap: f32,
    /// Design-unit gap inside a section and before a strip caption.
    pub(super) inner_gap: f32,
    /// Whole trading controls left off the tail.
    pub(super) hide: TailHide,
    /// Size cells Lite draws before omission.
    pub(super) size_n: usize,
    /// Sell cells Lite draws before omission.
    pub(super) sell_n: usize,
}

/// The fitted row: labels, cells, gap, and which tail controls remain.
pub(super) struct RowResolve {
    /// Labels and the launcher fold for this plan.
    pub(super) fit: RowFit,
    /// Size cells at the plan's density and drawn count.
    pub(super) size: strips::FittedCells,
    /// Sell cells at the plan's density and drawn count.
    pub(super) sell: strips::FittedCells,
    /// Design-unit root gap the row should use.
    pub(super) rule_gap: f32,
    /// Design-unit gap inside sections and before strip captions.
    pub(super) inner_gap: f32,
    /// Tail controls this plan omits.
    pub(super) hide: TailHide,
    /// Trading controls still drawn after tail omission.
    pub(super) shape: RowShape,
}

impl RowResolve {
    /// Whether the own-trade switch is drawn.
    ///
    /// Returns:
    ///     `true` when Lite shows it and the tail pass kept it.
    pub(super) fn draws_own(&self) -> bool {
        self.shape.own_trade
    }

    /// Whether the size section is drawn.
    ///
    /// An empty Lite strip stays (it is not a tail omission). A tail pass that dropped every
    /// size cell removes the section.
    ///
    /// Returns:
    ///     `true` when the size section is on the row.
    pub(super) fn draws_size(&self) -> bool {
        self.size.count() > 0 || self.hide.size_drop == 0
    }

    /// Whether the leverage button is drawn.
    ///
    /// Returns:
    ///     `true` when Lite shows leverage and the tail pass kept the button.
    pub(super) fn draws_lev(&self) -> bool {
        self.shape.leverage
    }

    /// Whether the MAX readout is drawn.
    ///
    /// Returns:
    ///     `true` when leverage is drawn and the tail pass kept MAX.
    pub(super) fn draws_max(&self) -> bool {
        self.draws_lev() && !self.hide.max
    }

    /// Whether the stop-loss value button is drawn.
    ///
    /// Returns:
    ///     `true` when the tail pass kept the button.
    pub(super) fn draws_sl(&self) -> bool {
        !self.hide.sl
    }

    /// Whether the stop-loss toggle is drawn.
    ///
    /// Returns:
    ///     `true` when the tail pass kept the toggle.
    pub(super) fn draws_sl_toggle(&self) -> bool {
        !self.hide.sl_toggle
    }

    /// Whether the risk section (and its rule) is drawn.
    ///
    /// Returns:
    ///     `true` when at least one of the stop-loss controls remains.
    pub(super) fn draws_sl_section(&self) -> bool {
        self.draws_sl() || self.draws_sl_toggle()
    }

    /// Whether the take-profit button is drawn.
    ///
    /// Returns:
    ///     `true` when Lite shows it and the tail pass kept it.
    pub(super) fn draws_tp(&self) -> bool {
        self.shape.take_profit
    }

    /// Whether any sell cell is drawn.
    ///
    /// Returns:
    ///     `true` when Lite shows the strip and at least one cell remains.
    pub(super) fn draws_sells(&self) -> bool {
        self.shape.sells
    }

    /// Whether the exit section (and its rule) is drawn.
    ///
    /// Returns:
    ///     `true` when take profit or a sell cell remains.
    pub(super) fn draws_exit(&self) -> bool {
        self.draws_tp() || self.draws_sells()
    }

    /// Whether Live / Pause is drawn.
    ///
    /// Returns:
    ///     `true` when Lite shows it and the tail pass kept it.
    pub(super) fn draws_live(&self) -> bool {
        self.shape.live
    }
}

/// Which of the row's optional LABELS fit a window of width `chrome_width`.
///
/// The row's controls do not shrink, so at some width the labels are all that is left to give. This
/// is the one place that decides which ones go, and it resolves them to the values the row renders
/// so nothing downstream can reach a different conclusion.
///
/// The thresholds nest by construction: each rung adds one optional label to the unsheddable row
/// budget. Eight direct comparisons therefore decide the eight-rung ladder without enumerating
/// combinations of visible labels.
///
/// Yield order, most expendable first. Every rung sheds a LABEL. Omitting a whole trading control
/// is [`resolve_row`]'s later pass, not this ladder.
/// The exchange max-order VALUE is deliberately absent from this ladder: it is a permanent readout,
/// so it sits in the unsheddable budget and never leaves the row. Only the word naming it yields —
/// and it yields before anything that names a TRADING control, because the value it labels keeps a
/// tooltip that says what the figure is.
///
/// 1. **the Screener button's label** — the first of all: its pie glyph keeps the full tooltip, and
///    being the top rung it leaves every threshold below it where it was;
/// 2. **the max-order caption** — the value stays, and its tooltip already names it;
/// 3. **the `Sell` caption** — its strip stands against the `TP` button, which names the same
///    concept one control away;
/// 4. **the Analytics button's label** — its dashboard glyph keeps the full tooltip;
/// 5. **the Strategies button's label** — its bot glyph keeps the full tooltip;
/// 6. **the Settings button's label** — the gear glyph keeps the full tooltip;
/// 7. **the `Size, ` noun** — six numeric presets at the head of a trading toolbar are recognisable
///    without being named;
/// 8. **the unit** — last, because it is the one fact the digits cannot carry themselves. Even
///    then the cell tooltip still spells it out.
///
/// Measured from the REAL cell widths, which depend on the preset values and the font size, rather
/// than from constant thresholds: a fixed threshold cannot model a width that varies. The budget
/// includes the TRAILING CLUSTER — comparing against the window width alone would keep labels
/// visible while the window buttons are already pushed off the right edge.
///
/// Args:
///     cx: Application context supplying theme-aware scale and text measurements.
///     chrome_width: Available toolbar width in logical pixels.
///     size: Pre-fitted manual-size cells.
///     sell: Pre-fitted sell-percentage cells.
///     captions: Label and toggle widths for the active typography.
///     max_width: Width of this frame's formatted maximum order amount.
///     shape: Which controls the row draws this frame; a control Lite hides is not budgeted.
///     budget: Root gap, in-section gap and the tail controls already omitted.
///
/// Returns:
///     Optional captions and complete launcher widths for the current row.
#[allow(clippy::too_many_arguments)]
pub(super) fn row_fit(
    cx: &App,
    chrome_width: f32,
    size: &strips::FittedCells,
    sell: &strips::FittedCells,
    captions: &Captions,
    max_width: f32,
    shape: RowShape,
    budget: RowBudget,
) -> RowFit {
    let hide = budget.hide;
    let root_px = design::ui_value(cx, budget.rule_gap);
    let inner_px = design::ui_value(cx, budget.inner_gap);
    let fw = |v: f32| design::font_w(cx, v);
    let shape = shape.after(hide, budget.sell_n);
    let max_drawn = shape.leverage && !hide.max;
    let size_section = !(budget.size_n > 0 && hide.size_drop >= budget.size_n);
    // Everything the row cannot shed, with the settings button at its icon-only width. The SL
    // toggle is the one entry the row does not render from a width — the widget sizes itself, so
    // the budget reads the live density-default metrics via [`sl_toggle_width`].
    // A control Lite hides costs nothing: `when` keeps each term next to the control it budgets.
    let when = |drawn: bool, width: f32| if drawn { width } else { 0.0 };
    // Five launchers, less the ones Lite hides (a folded one is still budgeted: the fold below
    // trades it for the overflow button).
    let hidden_launchers = shape.launchers.iter().filter(|&&v| !v).count() as f32;
    let controls = size.total_width()
        + sell.total_width()
        + when(shape.leverage, fw(LEV_W))
        + when(!hide.sl, fw(SL_W))
        + when(shape.take_profit, fw(TP_W))
        + when(!hide.sl_toggle, captions.stop)
        + when(shape.own_trade, own_trade_toggle_width(cx))
        + when(shape.live, captions.live)
        + design::glyph_btn_w(cx) * 5.0
        - design::glyph_btn_w(cx) * hidden_launchers
        // The exchange max-order VALUE is permanent on a row that fits — outcome 4 asks for a
        // readout that stays on the row — so it belongs in the budget rather than on the ladder.
        // Measured from the REAL rendered string: a coin's cap runs from three digits to nine.
        // The tail pass may omit it, whole, once every control to its right is already gone.
        + when(max_drawn, max_width);
    let (rules, root_gaps, inner_gaps) = gap_counts(shape, hide, size_section);
    let gaps = root_px * root_gaps + inner_px * inner_gaps;
    let inset = design::ui_value(cx, design::HEADER_PAD_X);
    let base = inset * 2.0 + controls + rules + gaps;
    // A caption costs its own width plus the gap separating it from its strip. That gap is the
    // section's inner gap, which shrinks with `budget.inner_gap` down to zero.
    let unit_caption_width = captions.unit + inner_px;
    let full_caption_width = captions.size + inner_px;
    let [
        screener_width,
        analytics_width,
        strategies_width,
        settings_width,
    ] = captions.launchers;
    let ladder = label_ladder(
        chrome_width,
        LabelWidths {
            icon_only: base,
            size_unit: if size_section {
                unit_caption_width
            } else {
                0.0
            },
            size_noun: if size_section {
                (full_caption_width - unit_caption_width).max(0.0)
            } else {
                0.0
            },
            // A label Lite does not draw takes a zero-width rung: it can never be the one that
            // makes the row overflow.
            settings: when(
                shape.shows(Launcher::Settings),
                settings_width - design::glyph_btn_w(cx),
            ),
            strategies: when(
                shape.shows(Launcher::Strategies),
                strategies_width - design::glyph_btn_w(cx),
            ),
            analytics: when(
                shape.shows(Launcher::Analytics),
                analytics_width - design::glyph_btn_w(cx),
            ),
            sell: when(shape.sells, captions.sell + inner_px),
            // Measured from the REAL rendered strings, not a constant: the digit count of a max
            // order differs by orders of magnitude between coins, and the caption is localized.
            max_order_caption: when(max_drawn, captions.max_width + inner_px),
            screener: when(
                shape.shows(Launcher::Screener),
                screener_width - design::glyph_btn_w(cx),
            ),
        },
    );

    let size_caption = if !size_section {
        None
    } else if ladder.size_noun {
        Some(size_caption_text())
    } else {
        ladder.size_unit.then(|| SharedString::from(SIZE_UNIT))
    };
    // Past the last label rung the launchers themselves fold into the overflow button. Each one
    // costs its glyph and an in-section gap. A section a fold empties also frees its rule and the
    // two root gaps beside it, and has one in-section gap less than it had launchers. Count exactly:
    // less leaves the gaps tighter than they need to be, more runs the overflow button past the edge.
    let launcher_w = design::glyph_btn_w(cx) + inner_px;
    let section = root_px * 2.0 + 1.0 - inner_px;
    // A wider replacement can borrow up to 16 design pixels of extra room
    // before cells are dropped. Only a shortfall after folding reduces the edge insets.
    let room = if hide.size_drop == 0 && budget.size_n > 1 {
        size.replacement_width
            .min(2. * design::ui_value(cx, design::CHROME_GAP))
    } else {
        0.
    };
    let mut launchers = launcher_fold_among(
        chrome_width + room,
        LauncherFoldWidths {
            icon_only: base,
            launcher: launcher_w,
            // Without Settings the overflow button creates its own section.
            overflow: launcher_w + when(!shape.shows(Launcher::Settings), section),
            section,
        },
        shape.launchers,
    );
    // Keep the full inset wherever possible. A pinned result still needs contraction.
    let used = when(!launchers.pinned, (launchers.width - chrome_width).max(0.));
    launchers.width -= used;
    RowFit {
        inset: px(inset - used * 0.5),
        launchers,
        size_caption,
        sell_caption: (ladder.sell && shape.sells).then(|| SharedString::from(SELL_CAPTION)),
        screener_width: ladder.screener.then_some(screener_width),
        analytics_width: ladder.analytics.then_some(analytics_width),
        strategies_width: ladder.strategies.then_some(strategies_width),
        settings_width: ladder.settings.then_some(settings_width),
        max_order_caption: (ladder.max_order_caption && max_drawn)
            .then(|| captions.max_order.clone()),
    }
}

/// Widest gap in `lo..=hi` that `fits`, or `None` when even `lo` does not.
fn widest_gap(lo: f32, hi: f32, fits: impl Fn(f32) -> bool) -> Option<f32> {
    if fits(hi) {
        return Some(hi);
    }
    if !fits(lo) {
        return None;
    }
    let (mut lo, mut hi) = (lo, hi);
    for _ in 0..8 {
        let mid = (lo + hi) * 0.5;
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(lo)
}

/// Ask the same row budget for its last legal contraction. Width zero forces every
/// launcher to fold, so only the reserved sizes, stop controls and overflow remain.
pub(super) fn minimum_width(
    cx: &App,
    size_labels: [String; 6],
    focus: strips::SizeFocus,
    shape: RowShape,
) -> f32 {
    let compact = moon_ui::MoonSegmentDensity::Compact;
    let size = strips::FittedCells::fit_density(cx, size_labels, 6, compact).for_size(1, focus);
    let mut hide = TailHide::none();
    while let Some(next) = hide.omit_optional(shape, 0, 0) {
        hide = next;
    }
    let budget = RowBudget {
        rule_gap: 0.,
        inner_gap: 0.,
        hide,
        size_n: size.count(),
        sell_n: 0,
    };
    row_fit(
        cx,
        0.,
        &size,
        &size.with_count(0),
        &Captions::measure(cx, [0.; 4], ""),
        0.,
        shape,
        budget,
    )
    .launchers
    .width
}

/// Choose the row that fits, giving way in steps and dropping a control only as the last one.
///
/// A row that fits at regular density and [`design::CHROME_GAP`] is returned as-is, so a wide
/// window does not pay for a search. A pinned row takes compact preset cells; then the gaps INSIDE
/// its sections tighten, down to [`INNER_GAP_MIN`]; then the gaps BETWEEN sections do. A row
/// starved past both closes what is left of the inner gaps too, and only when that is not enough
/// omits a whole control from the tail, opening the gaps back up after each one.
///
/// Args:
///     cx: Application context supplying theme-aware scale and text measurements.
///     chrome_width: Available toolbar width in logical pixels.
///     size_labels: The six order-size labels.
///     sell_labels: The six sell-percentage labels.
///     size_n: How many size cells Lite draws.
///     own_scale: A preset-specific scale additionally reserves both stop controls.
///     sell_n: How many leading sell cells Lite draws.
///     focus: The selection, active input and extra size button of this placement.
///     captions: Fixed labels and toggle widths in this window.
///     max_order_value: The max-order figure as it will be rendered.
///     shape: Which controls Lite draws this frame.
///
/// Returns:
///     The cells, gap, and tail omission the row should draw.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_row(
    cx: &App,
    chrome_width: f32,
    size_labels: [String; 6],
    sell_labels: [String; 6],
    size_n: usize,
    own_scale: bool,
    sell_n: usize,
    focus: strips::SizeFocus,
    captions: &Captions,
    max_order_value: &str,
    shape: RowShape,
) -> RowResolve {
    let pack = |size, sell, (rule_gap, inner_gap), hide, fit| RowResolve {
        fit,
        size,
        sell,
        rule_gap,
        inner_gap,
        hide,
        shape: shape.after(hide, sell_n),
    };
    // A changed maximum affects its own width, never the translated captions.
    let max_width = caption_width(cx, max_order_value);
    let measure = |size: &strips::FittedCells,
                   sell: &strips::FittedCells,
                   (rule_gap, inner_gap): (f32, f32),
                   hide: TailHide| {
        row_fit(
            cx,
            chrome_width,
            size,
            sell,
            captions,
            max_width,
            shape,
            RowBudget {
                rule_gap,
                inner_gap,
                hide,
                size_n,
                sell_n,
            },
        )
    };

    let full = design::CHROME_GAP;
    // Never let an optional omission remove the mouse route back to B1.
    let size = strips::FittedCells::fit(cx, size_labels.clone(), 6).for_size(size_n, focus);
    let sell = strips::FittedCells::fit(cx, sell_labels.clone(), sell_n);
    let fit = measure(&size, &sell, (full, full), TailHide::none());
    if !fit.launchers.pinned {
        return pack(size, sell, (full, full), TailHide::none(), fit);
    }

    let compact = moon_ui::MoonSegmentDensity::Compact;
    let size_c = strips::FittedCells::fit_density(cx, size_labels, 6, compact);
    let sell_c = strips::FittedCells::fit_density(cx, sell_labels, sell_n, compact);
    let removable = size_n.saturating_sub(focus.minimum());
    let mut hide = TailHide::none();
    loop {
        let size = size_c.for_size(size_n.saturating_sub(hide.size_drop), focus);
        let sell = sell_c.with_count(sell_n.saturating_sub(hide.sell_drop));
        let fits =
            |rule: f32, inner: f32| !measure(&size, &sell, (rule, inner), hide).launchers.pinned;
        let gaps = widest_gap(INNER_GAP_MIN, full, |inner| fits(full, inner))
            .map(|inner| (full, inner))
            .or_else(|| {
                widest_gap(0.0, full, |rule| fits(rule, INNER_GAP_MIN))
                    .map(|rule| (rule, INNER_GAP_MIN))
            })
            .or_else(|| {
                widest_gap(0.0, INNER_GAP_MIN, |inner| fits(0.0, inner)).map(|inner| (0.0, inner))
            });
        let next = if own_scale {
            hide.omit_optional(shape, removable, sell_n)
        } else {
            hide.omit_next(shape, removable, sell_n)
        };
        match (gaps, next) {
            (None, Some(next)) => hide = next,
            (gaps, _) => {
                let gaps = gaps.unwrap_or((0.0, 0.0));
                let fit = measure(&size, &sell, gaps, hide);
                return pack(size, sell, gaps, hide, fit);
            }
        }
    }
}

/// Caption of the order-size group together with its unit.
///
/// Manual sizes are displayed as one USDT equivalent for the whole group and converted only when
/// an order targets a particular core.
///
/// The unit lives on the caption rather than in all six cells. Narrow layouts retain the compact
/// `USDT eq.` caption, and every cell tooltip repeats the same unit.
pub(super) fn size_caption_text() -> SharedString {
    SharedString::from("Size, USDT eq.")
}
