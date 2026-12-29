//! The Core Status alert configuration popover: the gear beside the mode control. One row per warning
//! axis — name, enable, "show on chart", alert sound, then the axis's thresholds — with each control's
//! caption above its value. Split out of `mod.rs` because it is a self-contained control.
//!
//! Enable lives in `WarnAxesCfg` (kept as bare bools for config back-compat); chart visibility, sound,
//! and thresholds live in `WarnParams`. Both persist through the backend; a change bumps the engine so
//! charts rebuild their badges.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonPalette, MoonPopover, MoonPopoverPlacement,
    h_flex, v_flex,
};
use rust_i18n::t;

use super::CoreStatusView;
use crate::Backend;
use crate::design;
use crate::panels::common::{
    RadioMark, SoundChoices, popup_close_button, popup_title, radio_items,
};
use moon_core::config::layout::{WarnAxesCfg, WarnParams};

// Design-reference column widths, at UI scale 1.0 and Font-slider delta 0, so every control lines
// up in a table down the rows. The widest row (a latency axis: 4 params) sets the total; shorter
// rows pad empty param slots so their sound column still lines up. Gap between columns is
// `COL_GAP`. Nothing here is a rendered pixel — every one of them goes through
// [`WarnCfgMetrics`], which is the only place a scale is applied.
const NAME_W: f32 = 138.0;
const ON_W: f32 = 30.0;
const CHART_W: f32 = 34.0;
const PARAM_W: f32 = 66.0;
/// Sound column: the picker at its widest built-in name (`ComeGetSome`), the 4-unit gap and the ▶.
const SOUND_W: f32 = 168.0;
/// Rendered room the ▶ and its gap take out of [`SOUND_W`]; the picker is capped at the rest.
const SOUND_PLAY_W: f32 = 34.0;
const COL_GAP: f32 = 6.0;
/// Design-reference caption-row and control-row heights, so every column's caption and control line
/// up on the same two baselines down the whole table (the checkboxes, steppers and the sound row all
/// centre in the control band).
const CAP_H: f32 = 12.0;
const CTRL_H: f32 = 28.0;
/// The most threshold columns any row has (the latency axes: yellow, red, window, hold).
const MAX_PARAMS: usize = 4;
/// Every column of one row at its least width, in order: name, on, chart, four params, sound.
/// The row is these plus the seven gaps between them, derived and never restated as a literal —
/// the trailing controls ended up outside the box the last time two numbers had to agree and only
/// one of them changed.
const BASE_COLS: [f32; COLS] = [
    NAME_W, ON_W, CHART_W, PARAM_W, PARAM_W, PARAM_W, PARAM_W, SOUND_W,
];
/// Columns of one row.
const COLS: usize = 4 + MAX_PARAMS;
/// Positions in [`BASE_COLS`]; the thresholds start at `COL_PARAM`.
const COL_NAME: usize = 0;
const COL_ON: usize = 1;
const COL_CHART: usize = 2;
const COL_PARAM: usize = 3;
const COL_SOUND: usize = COL_PARAM + MAX_PARAMS;
/// Slack over the row width.
///
/// The sound column's `MoonDropdown` resolves its trigger and menu as `(width * text_scale).max(
/// minimum readable)`, so its real width can exceed what was asked for on a long localized label.
/// This is the margin that keeps the ▶ button inside the box when it does.
const ROW_SLACK: f32 = 16.0;
/// Ratio between a rendered font size and the line box GPUI lays it out in.
///
/// Raw GPUI text with no explicit line height gets its font's own, a little over 1.25x the size.
/// A fixed band shorter than that clips the glyphs rather than overflowing visibly, which is why
/// the two band heights below take it as a floor.
const LINE_BOX: f32 = 1.3;
/// Every rendered dimension of the alert table, resolved once from the active scales.
///
/// The popup mixes two scales that MoonUI moves independently: its captions and values are raw
/// GPUI text on the terminal's text channel (`design::t_caption` / `design::t_body`, which grow
/// with the body text's step above the base text, `design::BODY_TEXT - base_text`, +3), while its
/// `MoonCheckbox`, `MoonButton` steppers and the ▶ box are MoonUI widgets on the UI scale. A column sized on one
/// of the two is wrong whenever the other is larger: on the UI scale the text outgrew its column
/// at the stock config, and on the font scale a widened UI would push the widgets out.
///
/// So every HORIZONTAL length takes `max(ui, font_width)` — wide enough for whichever occupant is
/// bigger — and the popover is told the result in ALREADY-RENDERED pixels
/// (`MoonPopover::content_width`) rather than through `content_width_ui` or `content_width_font`,
/// because neither single-scale policy can bound a row that holds both.
///
/// [`Self::resolve`] is pure and takes no context, so the geometry is testable without a window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WarnCfgMetrics {
    /// The one scale every horizontal design-reference length is multiplied by.
    w_scale: f32,
    /// Rendered column widths, in [`BASE_COLS`]' order.
    cols: [f32; COLS],
    /// Rendered height of the caption band.
    cap_h: f32,
    /// Rendered height of the control band.
    ctrl_h: f32,
}

impl WarnCfgMetrics {
    /// Resolve the table's geometry for one pair of active scales.
    ///
    /// Args:
    ///     ui: The UI geometry scale (`MoonThemeTokens::ui(1.0)`).
    ///     font_w: The font WIDTH scale (`MoonThemeTokens::font_width_scale`), which is the pure
    ///         multiply `MoonPopover` itself uses — not the ADDITIVE `font()` used for text sizes.
    ///     cap_px: The rendered caption font size.
    ///     body_px: The rendered body font size.
    ///     action_h: The rendered height of a density-tier button, from
    ///         `design::action_control_h_value`. The control band can never be shorter than the
    ///         tallest control standing in it.
    ///
    /// Returns:
    ///     The resolved metrics.
    fn resolve(ui: f32, font_w: f32, cap_px: f32, body_px: f32, action_h: f32) -> Self {
        let w_scale = ui.max(font_w).max(0.25);
        Self {
            w_scale,
            cols: BASE_COLS.map(|base| base * w_scale),
            cap_h: (CAP_H * ui).max(cap_px * LINE_BOX),
            ctrl_h: (CTRL_H * ui).max(body_px * LINE_BOX).max(action_h),
        }
    }

    /// Widen every column whose caption needs more than its base width.
    ///
    /// Args:
    ///     captions: Rendered width of each column's widest caption, in [`BASE_COLS`]' order.
    fn follow(mut self, captions: [f32; COLS]) -> Self {
        for (col, caption) in self.cols.iter_mut().zip(captions) {
            *col = col.max(caption);
        }
        self
    }

    /// Scale one design-reference horizontal length into rendered pixels.
    fn w(self, base: f32) -> Pixels {
        px(base * self.w_scale)
    }

    /// The rendered width one row occupies: its eight columns and the seven gaps between them.
    fn row_w(self) -> f32 {
        self.cols.iter().sum::<f32>() + (COLS - 1) as f32 * COL_GAP * self.w_scale
    }

    /// The rendered CONTENT width the popover is told to paint: the row plus [`ROW_SLACK`].
    ///
    /// Built ON TOP of [`Self::row_w`] rather than beside it, so the box and the row it has to
    /// hold cannot drift apart — `MoonPopover` adds its own padding and border around this, and the
    /// content root pads itself with nothing.
    fn content_w(self) -> f32 {
        self.row_w() + ROW_SLACK * self.w_scale
    }
}

/// Read the active scales and resolve [`WarnCfgMetrics`].
///
/// Args:
///     cx: Application context used to read active theme tokens.
///
/// Returns:
///     The table geometry for the current theme, font slider and UI scale.
fn warn_cfg_metrics(cx: &App) -> WarnCfgMetrics {
    WarnCfgMetrics::resolve(
        design::ui_value(cx, 1.0),
        design::font_scale(cx),
        f32::from(design::t_caption(cx)),
        f32::from(design::t_body(cx)),
        design::action_control_h_value(cx),
    )
    .follow(caption_widths(cx))
}

/// The rendered width of every column's widest caption, over all the rows; the name column's is
/// its widest row name.
fn caption_widths(cx: &App) -> [f32; COLS] {
    let caption = |text: &str| design::ui_caption_text_width(cx, text, 400.0).ceil() + 1.0;
    let mut widths = [0.0_f32; COLS];
    widths[COL_ON] = caption(&t!("core_status.warn_cfg.col.on"));
    widths[COL_CHART] = caption(&t!("core_status.warn_cfg.col.chart"));
    widths[COL_SOUND] = caption(&t!("core_status.warn_cfg.col.sound"));
    for row in &WARN_ROWS {
        let name = design::mono_body_text_width(cx, &t!(row.name), 400.0).ceil() + 1.0;
        widths[COL_NAME] = widths[COL_NAME].max(name);
        for (i, param) in (row.params)().iter().enumerate() {
            let col = &mut widths[COL_PARAM + i];
            *col = col.max(caption(&caption_for(&param.cap, param.unit)));
        }
    }
    widths
}

/// One row of the table: what its geometry and its captions are made of.
struct WarnRow {
    /// Prefix of the row's element ids.
    id: &'static str,
    /// Locale key of its name.
    name: &'static str,
    /// Its thresholds, left to right.
    params: fn() -> Vec<Param>,
}

/// Every row of the table, top to bottom: the rows drawn and the rows measured.
const WARN_ROWS: [WarnRow; 7] = [
    WarnRow {
        id: "cpu",
        name: "core_status.warn_cfg.cpu",
        params: cpu_params,
    },
    WarnRow {
        id: "mem",
        name: "core_status.warn_cfg.mem",
        params: mem_params,
    },
    WarnRow {
        id: "conn",
        name: "core_status.warn_cfg.conn",
        params: Vec::new,
    },
    WarnRow {
        id: "ping",
        name: "core_status.warn_cfg.ping",
        params: ping_params,
    },
    WarnRow {
        id: "exch",
        name: "core_status.warn_cfg.exch",
        params: exch_params,
    },
    WarnRow {
        id: "api",
        name: "core_status.warn_cfg.api",
        params: api_params,
    },
    WarnRow {
        id: "api_quota",
        name: "core_status.warn_cfg.api_quota",
        params: quota_params,
    },
];

/// One row's "show on chart" state and its writer, or `None` for an axis that cannot be drawn on a
/// chart at all — which leaves that column EMPTY rather than showing a checkbox whose state would
/// mean nothing.
type ChartToggle = Option<(bool, fn(&mut WarnParams, bool))>;

/// Unit a threshold value is shown in.
#[derive(Clone, Copy)]
enum Unit {
    /// Percent, e.g. `70%`.
    Pct,
    /// Percent above a baseline, e.g. `+12%`.
    PctRel,
    /// A multiple of the baseline, e.g. `×2`.
    Mult,
    /// Seconds.
    Sec,
    /// Days.
    Day,
    /// A bare count of things, with the noun in the caption ("Мин. запросов").
    Count,
}

/// One threshold control on a warning row: its caption, current value, bounds, and how to read/write
/// it on `WarnParams`. Getters/setters are non-capturing `fn`s (Copy), so the row builder stays generic.
struct Param {
    /// Localized caption shown above the value.
    cap: SharedString,
    /// Read the current value from the params.
    get: fn(&WarnParams) -> u16,
    /// Write a new value into the params.
    set: fn(&mut WarnParams, u16),
    /// Inclusive bounds and step for the ± steppers.
    min: u16,
    max: u16,
    step: u16,
    /// How the value is rendered.
    unit: Unit,
}

impl CoreStatusView {
    /// The alert popover: a gear beside the mode control, one row per warning axis. Unchecking "enable"
    /// stops the backend recording that axis AND hides its history; "chart" toggles only the badge/line
    /// drawing; the thresholds retune detection live.
    pub(super) fn warn_gear(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let gear = MoonButton::new(self.block.element_id("core-status-warn-gear"))
            .label("⚙")
            .variant(MoonButtonVariant::Ghost)
            .tooltip(t!("core_status.warn_cfg.title").to_string())
            .render();

        let mut popover = MoonPopover::new(self.block.element_id("core-status-warn-popover"))
            // Open BELOW the gear, right edge aligned to it so the wide panel grows left into the
            // strip rather than off the right edge of the window. Downward is what the gear's own
            // position asks for: it sits on the tab strip at the TOP of the panel, so a popup above
            // it covered the chrome and read as detached from the control that opened it.
            .placement(MoonPopoverPlacement::BottomEnd)
            .close_on_content_click(false)
            // A `MoonDropdown` menu inside this popover paints in its OWN deferred layer, outside
            // this popover's box, and `on_mouse_down_out` is bounds-based and runs in the CAPTURE
            // phase — so the click that picks an item reads as "outside" and would shut the popover
            // before the pick landed. Until MoonUI suppresses that (see the Popover entry in
            // docs-internal/FORK_BUGS.md), outside-click dismissal has to be off here; the ✕ and the
            // gear are the dismissal paths.
            .overlay_closable(false)
            .open(self.warn_cfg_open)
            .on_open_change(move |open, _window, app| {
                view.update(app, |this, cx| {
                    this.warn_cfg_open = open;
                    cx.notify();
                });
            })
            .trigger(gear);
        // Built ONLY while open. `MoonPopover` takes its content eagerly, so a shut popover would
        // otherwise rebuild six warning rows — their steppers, sound dropdowns and locale lookups —
        // on every render of a panel that repaints on the ping cadence, and throw the tree away.
        if self.warn_cfg_open {
            let m = warn_cfg_metrics(cx);
            // Already-rendered pixels, resolved from the same metrics the rows lay themselves out
            // with — see `WarnCfgMetrics` for why neither `content_width_ui` nor
            // `content_width_font` can bound this row on its own.
            popover = popover.content_width(m.content_w()).content(
                crate::problem_report::covers::guarded_layer(self.warn_cfg_content(m, cx)),
            );
        }
        popover
    }

    /// Builds the alert popover's body: the head row plus one row per warning axis.
    ///
    /// Split from [`Self::warn_gear`] so it is only called while the popover is open.
    ///
    /// Args:
    ///     m: The table's geometry.
    ///     cx: Core Status view context.
    ///
    /// Returns:
    ///     The popover content tree.
    fn warn_cfg_content(&self, m: WarnCfgMetrics, cx: &Context<Self>) -> AnyElement {
        let axes = self.backend.read(cx).warn_axes();
        let params = self.backend.read(cx).warn_params();

        // Title row with an explicit close control, matching the other settings popups. It is not
        // decoration here: outside-click dismissal is off (see `warn_gear`), so the ✕ is what keeps
        // this popover closable.
        let head = h_flex()
            .w_full()
            .items_center()
            .gap(design::ui_px(cx, 6.0))
            .child(popup_title(
                t!("core_status.warn_cfg.title"),
                MoonPalette::active(cx),
                cx,
            ))
            .child(popup_close_button(
                "core-status-warn-close",
                cx.listener(|this, _, _w, cx| {
                    this.warn_cfg_open = false;
                    cx.notify();
                }),
            ));

        // Chrome is MoonPopover's; see `popover_contents_do_not_paint_a_second_surface`.
        v_flex()
            .id("core-status-warn-content")
            .w_full()
            .gap(design::ui_px(cx, 2.0))
            .child(head)
            .child(self.warn_row(
                m,
                0,
                axes.cpu,
                |a, on| a.cpu = on,
                Some((params.cpu.chart, |p, on| p.cpu.chart = on)),
                params.cpu.sound.clone(),
                |p, s| p.cpu.sound = s,
                cx,
            ))
            .child(self.warn_row(
                m,
                1,
                axes.mem,
                |a, on| a.mem = on,
                Some((params.mem.chart, |p, on| p.mem.chart = on)),
                params.mem.sound.clone(),
                |p, s| p.mem.sound = s,
                cx,
            ))
            .child(self.warn_row(
                m,
                2,
                axes.conn,
                |a, on| a.conn = on,
                Some((params.conn.chart, |p, on| p.conn.chart = on)),
                params.conn.sound.clone(),
                |p, s| p.conn.sound = s,
                cx,
            ))
            .child(self.warn_row(
                m,
                3,
                axes.ping,
                |a, on| a.ping = on,
                Some((params.ping.chart, |p, on| p.ping.chart = on)),
                params.ping.sound.clone(),
                |p, s| p.ping.sound = s,
                cx,
            ))
            .child(self.warn_row(
                m,
                4,
                axes.exch,
                |a, on| a.exch = on,
                Some((params.exch.chart, |p, on| p.exch.chart = on)),
                params.exch.sound.clone(),
                |p, s| p.exch.sound = s,
                cx,
            ))
            .child(self.warn_row(
                m,
                5,
                axes.api,
                |a, on| a.api = on,
                // No chart column: this axis has no per-second history to draw.
                None,
                params.api.sound.clone(),
                |p, s| p.api.sound = s,
                cx,
            ))
            .child(self.warn_row(
                m,
                6,
                axes.api_quota,
                |a, on| a.api_quota = on,
                // No chart column, for the same reason as the key above: a standing number the core
                // republishes every few minutes is not a per-second series.
                None,
                params.api_quota.sound.clone(),
                |p, s| p.api_quota.sound = s,
                cx,
            ))
            .into_any_element()
    }

    /// The [`WARN_ROWS`] entry `row` as fixed table columns: name · Вкл · Чарт · up to four thresholds ·
    /// sound. Each column is a fixed width, so the controls line up vertically down the rows; a row
    /// with fewer thresholds pads empty slots so its sound column still aligns.
    #[allow(clippy::too_many_arguments)]
    fn warn_row(
        &self,
        m: WarnCfgMetrics,
        row: usize,
        enabled: bool,
        set_enabled: fn(&mut WarnAxesCfg, bool),
        chart: ChartToggle,
        sound: Option<String>,
        set_sound: fn(&mut WarnParams, Option<String>),
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let first = row == 0;
        let WarnRow { id, name, params } = &WARN_ROWS[row];
        let id = *id;
        let controls = RowControls {
            on: enable_checkbox(
                format!("cs-warn-{id}-on"),
                enabled,
                &self.backend,
                set_enabled,
            )
            .into_any_element(),
            chart: chart.map(|(on, set_chart)| {
                chart_checkbox(format!("cs-warn-{id}-chart"), on, &self.backend, set_chart)
                    .into_any_element()
            }),
            params: params()
                .into_iter()
                .enumerate()
                .map(|(i, param)| {
                    let caption = caption_for(&param.cap, param.unit);
                    let stepper = self.stepper(format!("cs-warn-{id}-p{i}"), param, cx);
                    (caption, stepper.into_any_element())
                })
                .collect(),
            sound: self
                .sound_cell(m, id, sound, set_sound, cx)
                .into_any_element(),
        };
        warn_row_el(m, id, t!(*name).to_string(), first, controls, cx)
    }

    /// A `− value +` stepper writing one threshold through the backend on each click.
    fn stepper(&self, id: String, param: Param, cx: &Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let Param {
            get,
            set,
            min,
            max,
            step,
            unit,
            ..
        } = param;
        let cur = get(&self.backend.read(cx).warn_params());
        let bump = |backend: &Entity<Backend>, delta: i32| {
            let backend = backend.clone();
            move |_: &ClickEvent, _: &mut Window, app: &mut App| {
                backend.update(app, |b, cx| {
                    let mut pr = b.warn_params();
                    let v = get(&pr);
                    let next = if delta < 0 {
                        v.saturating_sub(step).max(min)
                    } else {
                        v.saturating_add(step).min(max)
                    };
                    set(&mut pr, next);
                    b.set_warn_params(pr);
                    b.mark_backend_dirty(cx);
                });
            }
        };
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                MoonButton::new(SharedString::from(format!("{id}-dec")))
                    .label("−")
                    .variant(MoonButtonVariant::Ghost)
                    .on_click(bump(&self.backend, -1)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text))
                    .font_family(design::mono())
                    .child(fmt_value(cur, unit)),
            )
            .child(
                MoonButton::new(SharedString::from(format!("{id}-inc")))
                    .label("+")
                    .variant(MoonButtonVariant::Ghost)
                    .on_click(bump(&self.backend, 1)),
            )
    }

    /// A sound dropdown (embedded stems + "none") with a preview ▶ button.
    fn sound_cell(
        &self,
        m: WarnCfgMetrics,
        id: &'static str,
        sound: Option<String>,
        set_sound: fn(&mut WarnParams, Option<String>),
        cx: &Context<Self>,
    ) -> impl IntoElement {
        // Row `None` is "no sound"; the catalog rows are addressed by index — `radio_items`
        // needs a `Copy` value. A stored name no file answers to is listed and marked rather
        // than dropped; see `SoundChoices`.
        let current = sound.unwrap_or_default();
        let choices = SoundChoices::for_current(&current);
        let cur: Option<usize> = choices.selected;
        let label = choices.selected_label().map_or_else(
            || t!("core_status.warn_cfg.sound_none").to_string(),
            |label| label.to_string(),
        );
        let backend = self.backend.clone();
        let options = std::iter::once((
            None::<usize>,
            SharedString::from(format!("{id}-none")),
            SharedString::from(t!("core_status.warn_cfg.sound_none").to_string()),
        ))
        .chain(
            choices
                .rows(id)
                .into_iter()
                .map(|(i, key, label)| (Some(i), key, label)),
        );
        let stems = std::rc::Rc::new(choices.stems);
        let items = radio_items(options, cur, RadioMark::Check, move |app, value| {
            let backend = backend.clone();
            let name = value.and_then(|i| stems.get(i).cloned());
            backend.update(app, |b, cx| {
                let mut pr = b.warn_params();
                set_sound(&mut pr, name);
                b.set_warn_params(pr);
                b.mark_backend_dirty(cx);
            });
        });
        let p = MoonPalette::active(cx);
        h_flex()
            .w_full()
            .items_center()
            .gap(m.w(4.0))
            .child(
                crate::panels::common::sound_dropdown(
                    SharedString::from(format!("cs-warn-{id}-snd")),
                    label,
                    crate::panels::common::SOUND_TRIGGER_MIN_W,
                    cx,
                )
                .trigger_variant(MoonButtonVariant::Soft)
                .fit_trigger_width(
                    crate::panels::common::SOUND_TRIGGER_MIN_W,
                    SOUND_W - SOUND_PLAY_W,
                )
                .items(items),
            )
            // The square preview, shared with the core-settings alert pickers so the two sound
            // controls in the application cannot drift apart. Its side IS the control band, so it
            // can neither outgrow the row it sits in nor leave a gap under it.
            .child(crate::panels::common::sound_preview_button(
                SharedString::from(format!("cs-warn-{id}-play")),
                cur.map(|_| current),
                px(m.ctrl_h),
                p,
                cx,
            ))
    }
}

/// The controls of one row, in the table's order.
struct RowControls {
    on: AnyElement,
    /// `None` for an axis no chart draws: its cell stays empty, caption included.
    chart: Option<AnyElement>,
    /// Each threshold's caption and stepper.
    params: Vec<(String, AnyElement)>,
    sound: AnyElement,
}

/// Lay one row out in the table's columns.
///
/// Args:
///     m: The table's geometry.
///     id: The row's id, for its cells' debug selectors.
///     name: The localized row name.
///     first: Whether this is the first row, which has no rule above it.
///     controls: The row's controls.
///     cx: Application context for palette and scale.
///
/// Returns:
///     The row.
fn warn_row_el(
    m: WarnCfgMetrics,
    id: &'static str,
    name: String,
    first: bool,
    controls: RowControls,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let n_params = controls.params.len();
    // Name column: an empty caption spacer keeps its control band level with the others, and the
    // name centres in that band (so it lines up with the checkboxes and steppers, not above them).
    let name = div()
        .w_full()
        .truncate()
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text))
        .child(name)
        .into_any_element();
    let (chart_caption, chart) = match controls.chart {
        Some(chart) => (t!("core_status.warn_cfg.col.chart").to_string(), chart),
        None => (String::new(), div().into_any_element()),
    };
    let cell = |col, control, caption| cell_el(m, id, col, control, caption, cx);
    h_flex()
        .w_full()
        .items_start()
        .gap(m.w(COL_GAP))
        .py(design::ui_px(cx, 5.0))
        // Only a separator BETWEEN rows — the first row has no line above it. Under the
        // Facet skin it fades toward the popup's edges.
        .when(!first, |el| {
            let el = el.border_t_1().border_color(rgb(p.border));
            if design::is_facet(cx) {
                design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
            } else {
                el
            }
        })
        .child(cell(COL_NAME, name, String::new()))
        .child(cell(
            COL_ON,
            controls.on,
            t!("core_status.warn_cfg.col.on").to_string(),
        ))
        .child(cell(COL_CHART, chart, chart_caption))
        .children(
            controls
                .params
                .into_iter()
                .enumerate()
                .map(|(i, (caption, stepper))| cell(COL_PARAM + i, stepper, caption)),
        )
        // Pad the missing threshold columns so the sound column lines up across every row.
        .children((n_params..MAX_PARAMS).map(|i| div().w(px(m.cols[COL_PARAM + i])).flex_none()))
        .child(cell(
            COL_SOUND,
            controls.sound,
            t!("core_status.warn_cfg.col.sound").to_string(),
        ))
        .into_any_element()
}

/// A fixed-width column: a centred caption on a fixed-height row above its control, which centres
/// in a fixed-height band. The two fixed heights make every caption and every control share the
/// same two baselines down the whole table.
fn cell_el(
    m: WarnCfgMetrics,
    id: &'static str,
    col: usize,
    control: AnyElement,
    caption: String,
    cx: &App,
) -> Div {
    let p = MoonPalette::active(cx);
    v_flex()
        .w(px(m.cols[col]))
        .flex_none()
        .gap(design::ui_px(cx, 3.0))
        .child(
            div()
                .h(px(m.cap_h))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .font_family(design::ui_font())
                .whitespace_nowrap()
                .when(!caption.is_empty(), |el| {
                    el.child(
                        div()
                            .debug_selector(move || format!("cs-warn-{id}-cap{col}"))
                            .flex_none()
                            .child(caption),
                    )
                }),
        )
        .child(
            div()
                .debug_selector(move || format!("cs-warn-{id}-ctl{col}"))
                .h(px(m.ctrl_h))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(control),
        )
}

/// The CPU axis' thresholds.
fn cpu_params() -> Vec<Param> {
    vec![
        Param {
            cap: t!("core_status.warn_cfg.p.threshold").into(),
            get: |p| u16::from(p.cpu.pct),
            set: |p, v| p.cpu.pct = v as u8,
            min: 40,
            max: 100,
            step: 5,
            unit: Unit::Pct,
        },
        Param {
            cap: t!("core_status.warn_cfg.p.hold").into(),
            get: |p| u16::from(p.cpu.hold),
            set: |p, v| p.cpu.hold = v as u8,
            min: 1,
            max: 30,
            step: 1,
            unit: Unit::Sec,
        },
    ]
}

/// The memory axis' thresholds.
fn mem_params() -> Vec<Param> {
    vec![
        Param {
            cap: t!("core_status.warn_cfg.p.growth").into(),
            get: |p| u16::from(p.mem.pct),
            set: |p, v| p.mem.pct = v as u8,
            min: 2,
            max: 50,
            step: 1,
            // A rise above the window minimum — a relative delta, like the ping bands.
            unit: Unit::PctRel,
        },
        Param {
            cap: t!("core_status.warn_cfg.p.window").into(),
            get: |p| p.mem.window,
            set: |p, v| p.mem.window = v,
            min: 10,
            max: 120,
            step: 5,
            unit: Unit::Sec,
        },
    ]
}

/// The core ping axis' thresholds.
fn ping_params() -> Vec<Param> {
    lat_params(
        |p| u16::from(p.ping.yellow),
        |p, v| p.ping.yellow = v as u8,
        |p| u16::from(p.ping.red),
        |p, v| p.ping.red = v as u8,
        |p| p.ping.window,
        |p, v| p.ping.window = v,
        |p| u16::from(p.ping.hold),
        |p, v| p.ping.hold = v as u8,
    )
}

/// The exchange latency axis' thresholds.
fn exch_params() -> Vec<Param> {
    lat_params(
        |p| u16::from(p.exch.yellow),
        |p, v| p.exch.yellow = v as u8,
        |p| u16::from(p.exch.red),
        |p, v| p.exch.red = v as u8,
        |p| p.exch.window,
        |p, v| p.exch.window = v,
        |p| u16::from(p.exch.hold),
        |p, v| p.exch.hold = v as u8,
    )
}

/// The API key axis' threshold.
fn api_params() -> Vec<Param> {
    vec![Param {
        cap: t!("core_status.warn_cfg.p.days").into(),
        get: |p| p.api.days,
        set: |p, v| p.api.days = v,
        min: 0,
        max: moon_core::config::layout::API_WARN_MAX_DAYS,
        step: 1,
        unit: Unit::Day,
    }]
}

/// The API quota axis' threshold.
fn quota_params() -> Vec<Param> {
    vec![Param {
        cap: t!("core_status.warn_cfg.p.min_requests").into(),
        get: |p| p.api_quota.min,
        set: |p, v| p.api_quota.min = v,
        // A floor of 0 disarms the axis without turning it off: no quota can sit below
        // zero, so nothing ever warns. The step is coarse because the numbers are in
        // the thousands — a stepper of 1 would need 5000 clicks to reach the default.
        min: 0,
        max: moon_core::config::layout::API_QUOTA_WARN_MAX,
        step: 500,
        unit: Unit::Count,
    }]
}

/// Build the four latency-axis threshold controls (yellow ×, red × of baseline, baseline window,
/// sustain).
#[allow(clippy::too_many_arguments)]
fn lat_params(
    get_y: fn(&WarnParams) -> u16,
    set_y: fn(&mut WarnParams, u16),
    get_r: fn(&WarnParams) -> u16,
    set_r: fn(&mut WarnParams, u16),
    get_w: fn(&WarnParams) -> u16,
    set_w: fn(&mut WarnParams, u16),
    get_h: fn(&WarnParams) -> u16,
    set_h: fn(&mut WarnParams, u16),
) -> Vec<Param> {
    vec![
        Param {
            cap: t!("core_status.warn_cfg.p.yellow").into(),
            get: get_y,
            set: set_y,
            min: 2,
            max: 100,
            step: 1,
            unit: Unit::Mult,
        },
        Param {
            cap: t!("core_status.warn_cfg.p.red").into(),
            get: get_r,
            set: set_r,
            min: 2,
            max: 100,
            step: 1,
            unit: Unit::Mult,
        },
        Param {
            cap: t!("core_status.warn_cfg.p.window").into(),
            get: get_w,
            set: set_w,
            min: 15,
            max: 300,
            step: 5,
            unit: Unit::Sec,
        },
        Param {
            cap: t!("core_status.warn_cfg.p.hold").into(),
            get: get_h,
            set: set_h,
            min: 1,
            max: 15,
            step: 1,
            unit: Unit::Sec,
        },
    ]
}

/// Render a threshold value with its unit.
fn fmt_value(v: u16, unit: Unit) -> String {
    match unit {
        Unit::Pct => format!("{v}%"),
        Unit::PctRel => format!("+{v}%"),
        Unit::Mult => format!("×{v}"),
        // Seconds and days move to the caption ("Окно (сек)"), so the value is just the number.
        Unit::Sec | Unit::Day | Unit::Count => v.to_string(),
    }
}

/// A threshold caption, with the unit appended in parentheses for a seconds or days value
/// ("Окно (сек)") so the stepper value stays a bare number.
fn caption_for(cap: &str, unit: Unit) -> String {
    match unit {
        Unit::Sec => format!("{cap} ({})", t!("core_status.warn_cfg.u.sec")),
        Unit::Day => format!("{cap} ({})", t!("core_status.warn_cfg.u.day")),
        _ => cap.to_string(),
    }
}

/// The enable checkbox: reflects `WarnAxesCfg` and writes the flipped set back to the backend.
fn enable_checkbox(
    id: String,
    checked: bool,
    backend: &Entity<Backend>,
    set: fn(&mut WarnAxesCfg, bool),
) -> impl IntoElement {
    let backend = backend.clone();
    MoonCheckbox::new(SharedString::from(id))
        .checked(checked)
        .on_change(move |ch: &bool, _w, app| {
            let on = *ch;
            backend.update(app, |b, cx| {
                let mut axes = b.warn_axes();
                set(&mut axes, on);
                b.set_warn_axes(axes);
                b.mark_backend_dirty(cx);
            });
        })
}

/// The "show on chart" checkbox: reflects `WarnParams` and writes the flipped set back.
fn chart_checkbox(
    id: String,
    checked: bool,
    backend: &Entity<Backend>,
    set: fn(&mut WarnParams, bool),
) -> impl IntoElement {
    let backend = backend.clone();
    MoonCheckbox::new(SharedString::from(id))
        .checked(checked)
        .on_change(move |ch: &bool, _w, app| {
            let on = *ch;
            backend.update(app, |b, cx| {
                let mut params = b.warn_params();
                set(&mut params, on);
                b.set_warn_params(params);
                b.mark_backend_dirty(cx);
            });
        })
}

#[cfg(test)]
mod tests;
