//! The "Candles and Trades" popup configures candle and trade-zone rendering for the ACTIVE tab
//! or detached window (the candlestick button beside ⚙; per-tab like the layout settings).
//! The tab spec persists to charts.json through `ChartTabSpec::candle_view`; tabs without an
//! override follow their KIND's default (`chart_tabs::apply_all`). The ⧉ button opens the row that
//! names which kinds of tab a press addresses and stores these settings as their default.
//! All controls are stateless segments or checkboxes. Candle colors for up, down, and neutral are
//! edited under Settings -> Interface in theme.toml and are shared by all windows.
//!
//! Only what is drawn AS candles or in their trade zone lives here. The two price lines and the
//! MoonShot corridor are lines over the plot and sit in the "Chart graphics" popup, with the
//! other lines — they used to be three checkboxes at the bottom of the trades frame.

use gpui::*;
use moon_core::config::auto_figures::TfId;
use moon_core::market::candles::{
    CANDLE_MODE_FILLED, CANDLE_MODE_OFF, CANDLE_MODE_OUTLINE, CANDLE_MODE_OUTLINE_IN_ZONE,
    CANDLE_ZONE_MAX, CandleViewCfg, is_candle_zone_max,
};
use moon_ui::{
    MoonAccent, MoonCheckbox, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonSegmentDensity,
    MoonSegmentItem, MoonSegmentedControl, h_flex, v_flex,
};
use rust_i18n::t;

use super::common::{LayoutPopupHost, StackSetting, seg_row};
use super::popup_slot::ChartPopup;
use crate::design;
use crate::panels::{
    popup_apply_all_button, popup_close_button, popup_group, popup_group_inset_px, popup_title,
};

/// Timeframes in minutes with their label keys, kept in sync with `CANDLE_TF_CHOICES_MIN`.
///
/// The one list behind this popup's row and the buttons in the host's header. The 30-second option
/// was removed entirely; legacy configs with `tf_min=0` are clamped to one minute by `tf_ms`.
const TFS: [(u32, &str); 7] = [
    (1, "chart_labels.tf.m1"),
    (5, "chart_labels.tf.m5"),
    (15, "chart_labels.tf.m15"),
    (30, "chart_labels.tf.m30"),
    (60, "chart_labels.tf.h1"),
    (240, "chart_labels.tf.h4"),
    (1440, "chart_labels.tf.d1"),
];

/// Design-reference side padding MoonUI gives a compact segment, and the largest size it draws a
/// segment label at (`moon/segment.rs`).
const TF_PAD_X: f32 = 8.0;
const TF_LABEL_SIZE: f32 = 12.0;
/// Weight of a selected segment label, the widest one a segment draws.
const TF_LABEL_WEIGHT: f32 = 500.0;

/// Modes with "Off" (a plain tick chart) first, followed by the Moonbot order.
const MODES: [u8; 4] = [
    CANDLE_MODE_OFF,
    CANDLE_MODE_FILLED,
    CANDLE_MODE_OUTLINE,
    CANDLE_MODE_OUTLINE_IN_ZONE,
];

/// Steps for how many recent candles are redrawn with trades, where zero means candles only.
///
/// The last step is Max ([`CANDLE_ZONE_MAX`]): the zone follows retained trades instead of a
/// count. The same steps are used for hiding recent candles.
const ZONES: [u16; 9] = [0, 1, 2, 3, 5, 10, 20, 50, CANDLE_ZONE_MAX];

/// Width of one zone or hide segment, in design units. Nine of these set the popup width.
const ZONE_SEG_W: f32 = 34.0;

pub(crate) const OUTLINES: [u8; 3] = [1, 2, 3];

/// Popup CONTENT width in rendered pixels. `MoonPopover` adds its own padding and border outside it.
///
/// Segments are rendered pixels (`MoonSegmentItem::width`, no item gap), so a row is exactly
/// `count * segment width`. The mode row is four 70-unit segments (280). The zone and hide rows
/// are nine 34-unit segments (306) once Max is included, and that row is now the widest — 306
/// is past the 280 the mode labels need, so the localized mode text keeps the slack it had.
/// The group frame's horizontal inset is added because it is taken out of this content box.
pub(super) fn content_width(cx: &App) -> Pixels {
    let zone_row = ZONES.len() as f32 * ZONE_SEG_W;
    let mode_row = MODES.len() as f32 * 70.0;
    px(zone_row.max(mode_row) + popup_group_inset_px(cx))
}

/// Label of one zone or hide step. Numeric steps print the count; Max prints `max_label`.
///
/// Args:
///     step: A value from [`ZONES`].
///     max_label: Localized "Max" text.
///
/// Returns:
///     The segment caption.
fn zone_step_text(step: u16, max_label: &str) -> String {
    if is_candle_zone_max(step) {
        max_label.to_string()
    } else {
        step.to_string()
    }
}

/// Build a multiline hint below a control.
// `t!` is not a `str`. The suggested rewrite drops `key` and calls a different macro.
#[allow(clippy::unnecessary_to_owned)]
fn hint_block(key: &str, p: MoonPalette, cx: &App) -> impl IntoElement {
    v_flex().children(
        t!(key)
            .to_string()
            .split('\n')
            .map(|line| {
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(line.to_string())
            })
            .collect::<Vec<_>>(),
    )
}

/// Build one checkbox bound to a single `CandleViewCfg` flag.
///
/// The popup's flag rows differ only in id, label and the field they write, so they share one
/// builder instead of a hand-rolled block each; `set` is a plain fn pointer because none of these
/// closures captures anything.
///
/// Args:
///     entity: Popup host, updated on toggle.
///     id: Per-host element identity prefix.
///     suffix: Element id suffix, unique within this popup.
///     label_key: Locale key for the label.
///     checked: Current value, read fresh on every render.
///     set: Writes the new value into the target's config.
///
/// Returns:
///     The checkbox.
fn flag_cb<T: CandlePopupHost>(
    entity: &Entity<T>,
    id: &str,
    suffix: &str,
    label_key: &str,
    checked: bool,
    set: fn(&mut CandleViewCfg, bool),
) -> impl IntoElement {
    let entity = entity.clone();
    MoonCheckbox::new(SharedString::from(format!("{id}-{suffix}")))
        .label(t!(label_key).to_string())
        .checked(checked)
        .on_change(move |ch: &bool, _w, app| {
            let v = *ch;
            write_cfg(&entity, app, |c| set(c, v));
        })
}

/// Edit the target config by loading its current value, mutating it, and applying it to the tab spec.
fn write_cfg<T: CandlePopupHost>(
    entity: &Entity<T>,
    app: &mut App,
    f: impl FnOnce(&mut CandleViewCfg),
) {
    entity.update(app, |this, cx| {
        let mut cfg = this.candle_view_current(cx);
        f(&mut cfg);
        this.apply_candle_view(cfg, cx);
    });
}

/// Only text and widths travel between frames. The selection always comes from the current host.
struct Timeframes {
    system: std::sync::Weak<TextSystem>,
    presentation: Option<std::rc::Weak<dyn std::any::Any>>,
    font: u64,
    pad: f32,
    locale: String,
    title: SharedString,
    labels: [(SharedString, f32); TFS.len()],
    width: f32,
}

impl Timeframes {
    /// Budgeting has only an App, and the mounted buttons can belong to another
    /// view. Both see the same window theme through GPUI's ambient snapshot.
    /// Windows following the app theme share its slot.
    fn read(cx: &App) -> std::rc::Rc<Self> {
        use std::{cell::RefCell, rc::Rc, sync::Arc};
        thread_local! {
            static ROWS: RefCell<Vec<Rc<Timeframes>>> = const { RefCell::new(Vec::new()) };
        }
        let font = design::text_metrics_key(cx, TF_LABEL_SIZE, TF_LABEL_WEIGHT, true);
        let pad = design::ui_value(cx, TF_PAD_X);
        let locale = rust_i18n::locale();
        let locale: &str = &locale;
        let system = Arc::downgrade(cx.text_system());
        let presentation = cx.ambient().map(Rc::downgrade);
        ROWS.with_borrow_mut(|rows| {
            let same = |row: &Self| match (&row.presentation, &presentation) {
                (Some(a), Some(b)) => a.ptr_eq(b),
                (None, None) => true,
                _ => false,
            };
            if let Some(last) = rows.iter().find(|row| same(row))
                && last.system.ptr_eq(&system)
                && last.font == font
                && last.pad == pad
                && last.locale == locale
            {
                return last.clone();
            }
            // Retire replaced themes and closed windows without retaining their snapshots.
            rows.retain(|row| {
                row.system.ptr_eq(&system)
                    && row
                        .presentation
                        .as_ref()
                        .is_none_or(|p| p.strong_count() > 0)
                    && !same(row)
            });
            #[cfg(test)]
            crate::chrome::tests::record::measurement("measure-timeframes");
            let labels = TFS.map(|(_, key)| {
                let label = t!(key).to_string();
                let text = design::ui_text_width(cx, &label, TF_LABEL_SIZE, TF_LABEL_WEIGHT, true);
                (SharedString::from(label), (text + 2. * pad).ceil())
            });
            let measured = Rc::new(Self {
                system,
                presentation,
                font,
                pad,
                locale: locale.to_string(),
                title: t!("chart.candles.tf").to_string().into(),
                width: labels.iter().map(|(_, width)| width).sum(),
                labels,
            });
            rows.push(measured.clone());
            measured
        })
    }

    /// The former 30-second choice clamps to the one-minute segment.
    fn choices(&self, selected: u32) -> impl Iterator<Item = (SharedString, f32, bool)> + '_ {
        TFS.iter()
            .zip(&self.labels)
            .map(move |((min, _), (text, width))| (text.clone(), *width, *min == selected.max(1)))
    }
}

/// Take the timeframe at `ix` of [`TFS`] for the target, from either place that offers them.
///
/// Only the timeframe: with candles switched off the choice is stored and lit, and the chart keeps
/// drawing trades alone until the mode says otherwise.
fn pick_tf<T: CandlePopupHost>(entity: &Entity<T>, app: &mut App, ix: usize) {
    if let Some((min, _)) = TFS.get(ix) {
        write_cfg(entity, app, |c| c.tf_min = *min);
    }
}

/// The timeframe buttons with nothing behind them yet, each exactly as wide as
/// [`timeframes_width`] budgets it.
fn timeframe_row(id: &'static str, cfg: CandleViewCfg, cx: &App) -> MoonSegmentedControl {
    let row = Timeframes::read(cx);
    MoonSegmentedControl::new(id)
        .accent(MoonAccent::Blue)
        .density(MoonSegmentDensity::Compact)
        .items(row.choices(cfg.tf_min).map(|(label, width, lit)| {
            MoonSegmentItem::new("", label)
                .width(width)
                .selected(lit)
                .tooltip(row.title.clone())
        }))
}

/// Rendered width of the whole row, for the header's budget.
pub(crate) fn timeframes_width(cx: &App) -> f32 {
    Timeframes::read(cx).width
}

/// The timeframe buttons of a chart host's header: the popup's row in one press, on the same target
/// and through the same write.
///
/// Args:
///     this: The chart host.
///     id: Element id, distinct per host.
///     cx: Host context.
pub(super) fn render_timeframes<T: CandlePopupHost>(
    this: &T,
    id: &'static str,
    place: super::placed::Placement,
    cx: &mut Context<T>,
) -> AnyElement {
    let entity = cx.entity();
    timeframe_row(id, this.candle_view_current(cx), cx)
        .on_click(move |ix, _, _, app| {
            if place.accepts(&entity, app) {
                pick_tf(&entity, app, ix);
            }
        })
        .render()
        .into_any_element()
}

/// Without a selected tab, draw the inactive timeframe buttons using the main chart defaults.
pub(super) fn timeframes_preview(backend: &Entity<crate::Backend>, cx: &App) -> AnyElement {
    let cfg = backend
        .read(cx)
        .layout
        .candle_view_for(moon_core::config::ChartTabKind::Main);
    timeframe_row("chart-timeframes", cfg, cx)
        .render()
        .into_any_element()
}

/// Render popup content by reading target values on every render for the stateless controls.
fn render_candle_popup<T: CandlePopupHost>(
    id: &str,
    entity: Entity<T>,
    cfg: CandleViewCfg,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    // --- Candles frame: time frame, mode, and outline thickness. ---
    let tf_row = {
        let entity = entity.clone();
        let row = Timeframes::read(cx);
        seg_row(
            format!("{id}-tf"),
            row.title.to_string(),
            row.choices(cfg.tf_min)
                .map(|(label, _, lit)| (label.to_string(), lit))
                .collect(),
            42.0,
            p,
            cx,
            move |ix, app| pick_tf(&entity, app, ix),
        )
    };
    let mode_label = |m: u8| -> String {
        match m {
            CANDLE_MODE_OFF => t!("chart.candles.mode_off").to_string(),
            CANDLE_MODE_FILLED => t!("chart.candles.mode_filled").to_string(),
            CANDLE_MODE_OUTLINE => t!("chart.candles.mode_outline").to_string(),
            _ => t!("chart.candles.mode_zone").to_string(),
        }
    };
    let mode_row = {
        let entity = entity.clone();
        seg_row(
            format!("{id}-mode"),
            t!("chart.candles.mode").to_string(),
            MODES
                .iter()
                .map(|m| (mode_label(*m), *m == cfg.mode.min(CANDLE_MODE_OFF)))
                .collect(),
            70.0,
            p,
            cx,
            move |ix, app| {
                if let Some(m) = MODES.get(ix) {
                    let m = *m;
                    write_cfg(&entity, app, |c| c.mode = m);
                }
            },
        )
    };
    let outline_row = {
        let entity = entity.clone();
        let cur = (cfg.outline_px.round() as u8).clamp(1, 3);
        seg_row(
            format!("{id}-outline"),
            t!("chart.candles.outline").to_string(),
            OUTLINES
                .iter()
                .map(|w| (format!("{w}"), *w == cur))
                .collect(),
            34.0,
            p,
            cx,
            move |ix, app| {
                if let Some(w) = OUTLINES.get(ix) {
                    let w = *w as f32;
                    write_cfg(&entity, app, |c| c.outline_px = w);
                }
            },
        )
    };

    // --- Trades frame: K-candle zone, hidden candles, limit, checkboxes, and neutral mode. ---
    let zone_row = {
        let entity = entity.clone();
        seg_row(
            format!("{id}-zone"),
            t!("chart.candles.zone").to_string(),
            ZONES
                .iter()
                .map(|k| {
                    (
                        zone_step_text(*k, &t!("chart.candles.zone_max")),
                        *k == cfg.trade_candles,
                    )
                })
                .collect(),
            ZONE_SEG_W,
            p,
            cx,
            move |ix, app| {
                if let Some(k) = ZONES.get(ix) {
                    let k = *k;
                    write_cfg(&entity, app, |c| c.trade_candles = k);
                }
            },
        )
    };
    // "Hide recent candles": these buckets draw no candles, only trades.
    let hide_row = {
        let entity = entity.clone();
        seg_row(
            format!("{id}-hide"),
            t!("chart.candles.hide").to_string(),
            ZONES
                .iter()
                .map(|k| {
                    (
                        zone_step_text(*k, &t!("chart.candles.zone_max")),
                        *k == cfg.hide_candles,
                    )
                })
                .collect(),
            ZONE_SEG_W,
            p,
            cx,
            move |ix, app| {
                if let Some(k) = ZONES.get(ix) {
                    let k = *k;
                    write_cfg(&entity, app, |c| c.hide_candles = k);
                }
            },
        )
    };
    let wicks_cb = flag_cb(
        &entity,
        id,
        "wicks",
        "chart.candles.wicks_in_zone",
        cfg.wicks_in_zone,
        |c, v| c.wicks_in_zone = v,
    );
    let neutral_cb = flag_cb(
        &entity,
        id,
        "neutral-zone",
        "chart.candles.neutral_in_zone",
        cfg.neutral_in_zone,
        |c, v| c.neutral_in_zone = v,
    );
    // Candle colors for up, down, and neutral are edited under Settings -> Interface. The single
    // theme is shared by all windows and stored with every color in theme.toml, so this only tells
    // users where to edit them.
    let colors_hint = div()
        .text_size(design::t_caption(cx))
        .text_color(rgb(p.text_muted))
        .child(t!("chart.candles.colors_hint").to_string());

    // The ⧉ "apply to all" icon mirrors the layout popup: distribute THIS target's settings to all
    // non-Main tabs and windows, include Main only when it is the source, then update the global
    // default inherited by new tabs.
    let apply_all_btn = {
        let entity = entity.clone();
        popup_apply_all_button(
            SharedString::from(format!("{id}-apply-all")),
            t!("chart.apply_all_tabs_windows").to_string(),
            move |_, _w, app: &mut App| {
                entity.update(app, |this, cx| this.arm_apply_press(cx));
            },
        )
    };

    // Chrome is MoonPopover's; see `popover_contents_do_not_paint_a_second_surface`.
    v_flex()
        .id(SharedString::from(format!("{id}-popup")))
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .child(popup_title(t!("chart.candles.title"), p, cx))
                .child(apply_all_btn)
                .child(popup_close_button(
                    SharedString::from(format!("{id}-close")),
                    {
                        let entity = entity.clone();
                        move |_, _w, app: &mut App| {
                            entity.update(app, |this, cx| this.close_candle_popup(cx));
                        }
                    },
                )),
        )
        .child(
            // Group ids are `&'static str`: they only need to be unique among their siblings, and
            // the enclosing root already carries the per-host prefix.
            popup_group("frame-candles", t!("chart.candles.frame_candles")).child(
                v_flex()
                    .gap(design::ui_px(cx, 6.0))
                    .child(tf_row)
                    .child(mode_row)
                    .child(hint_block("chart.candles.mode_hint", p, cx))
                    .child(outline_row),
            ),
        )
        .child(
            popup_group("frame-trades", t!("chart.candles.frame_trades")).child(
                v_flex()
                    .gap(design::ui_px(cx, 6.0))
                    .child(zone_row)
                    .child(hint_block("chart.candles.zone_hint", p, cx))
                    .child(hide_row)
                    .child(hint_block("chart.candles.hide_hint", p, cx))
                    .child(wicks_cb)
                    .child(neutral_cb)
                    .child(colors_hint),
            ),
        )
        .into_any_element()
}

/// `cfg` drawing candles of `tf`, or `None` when it already does. Candles switched off come back
/// filled: on a chart of trades alone the timeframe would show nowhere.
fn candles_of(mut cfg: CandleViewCfg, tf: TfId) -> Option<CandleViewCfg> {
    let off = cfg.mode == CANDLE_MODE_OFF;
    if cfg.tf_ms() == tf.ms() && !off {
        return None;
    }
    cfg.tf_min = (tf.ms() / 60_000) as u32;
    if off {
        cfg.mode = CANDLE_MODE_FILLED;
    }
    Some(cfg)
}

/// Host for the candle popup in either the tab strip or a detached-window header.
///
/// The target is the strip's active tab or the window panel. Applying and persisting use
/// [`LayoutPopupHost`] through `apply_tab_setting`; each host implements its own "apply to all".
pub(super) trait CandlePopupHost: LayoutPopupHost {
    /// Return the target's per-tab override, or `None` to follow the global default.
    fn candle_view_override(&self, cx: &App) -> Option<CandleViewCfg>;

    /// Return the target's effective settings: its override or its KIND's default.
    ///
    /// By kind, because a write STARTS from this value: resolving the Main default here would let
    /// the first edit on a torn-off window persist Main's settings as that window's own.
    fn candle_view_current(&self, cx: &App) -> CandleViewCfg {
        let kind = self.source_kind(cx);
        self.candle_view_override(cx)
            .unwrap_or_else(|| self.backend().read(cx).layout.candle_view_for(kind))
    }

    /// Apply settings to the target stacks and persist them in the tab spec.
    fn apply_candle_view(&mut self, cfg: CandleViewCfg, cx: &mut Context<Self>) {
        self.apply_tab_setting(StackSetting::CandleView(cfg), cx);
    }

    /// Switch the target to candles of `tf`, as a pick in this popup does; nothing to do when it
    /// draws them already. For a coin opened from a chart on that timeframe.
    fn show_candles_of(&mut self, tf: TfId, cx: &mut Context<Self>) {
        if let Some(cfg) = candles_of(self.candle_view_current(cx), tf) {
            self.apply_candle_view(cfg, cx);
        }
    }

    /// Close the popup.
    ///
    /// Ownership is checked by the slot, which is load-bearing: clicking the button while the popup
    /// is open makes `Popover` fire `on_open_change(false)` twice (outside-click handler, then the
    /// trigger re-arming).
    fn close_candle_popup(&mut self, cx: &mut Context<Self>) {
        self.close_chart_popup(ChartPopup::Candle, cx);
    }
}

/// Build the candles-and-trades popup: a `MoonPopover` anchored to the button that opens it.
///
/// The content is built ONLY while open — `MoonPopover` takes it eagerly, and this sits in a chart
/// host that repaints constantly.
///
/// Args:
///     this: The popup's host.
///     id_prefix: Per-host element identity prefix.
///     trigger: The button the popover anchors to.
///     cx: Host context.
///
/// Returns:
///     The trigger with its anchored popover.
pub(super) fn candle_popup_host<T: CandlePopupHost>(
    this: &T,
    id_prefix: &'static str,
    trigger: impl IntoElement,
    place: &super::placed::Placement,
    cx: &mut Context<T>,
) -> MoonPopover {
    let visible = place.owns(this) && this.popup_shows(ChartPopup::Candle);
    let place = place.clone();
    let open_entity = cx.entity();
    let mut popover = MoonPopover::new(SharedString::from(format!("{id_prefix}-popover")))
        // Anchored bottom-right of the button: growing left keeps the wide popup inside the
        // window rather than running off its right edge.
        .placement(MoonPopoverPlacement::BottomEnd)
        .content_width(f32::from(content_width(cx)))
        .close_on_content_click(false)
        .open(visible)
        .on_open_change(move |open, _window, app| {
            place.report(&open_entity, open, app, |this, cx| {
                this.report_chart_popup(ChartPopup::Candle, open, cx)
            });
        })
        .trigger(trigger);
    if !visible {
        return popover;
    }
    let p = MoonPalette::active(cx);
    let cfg = this.candle_view_current(cx);
    let entity = cx.entity();
    let row = crate::chart_tabs::apply_row::render_apply_row(
        this,
        id_prefix,
        vec![StackSetting::CandleView(cfg)],
        this.source_x_ppm(cx),
        p,
        cx,
    );
    popover = popover.content(
        v_flex()
            .gap_2()
            .children(row)
            .child(render_candle_popup(id_prefix, entity, cfg, p, cx)),
    );
    popover
}

#[cfg(test)]
mod tests;
