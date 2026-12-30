//! View-free summary card: advice, slice profits, changed fields and one inline consent.

use crate::problem_report::covers;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{MoonButton, MoonButtonVariant, MoonPalette, MoonProgress, MoonTag, h_flex, v_flex};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::super::estimate::duration_text;
use super::super::tapes::library::EngineState;
use super::{CheckRow, ConfirmModel, ProfitRow, SummaryModel, Verdict, progress_text};
use crate::analytics::summary::{fmt_signed, sign_color};
use crate::analytics::tuner::shared::{collapse_caret, tagged};
use crate::design;
use crate::design::{moon, moon_alpha};

/// A summary action updates its owning entity; the card never reads an entity itself.
type Act = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callbacks supplied by the production view or by a layout probe.
pub(in crate::analytics::tuner) struct SummaryActs {
    pub write: Act,
    pub confirm: Act,
    pub cancel: Act,
    pub copy: Act,
    pub reset: Act,
    pub stop: Act,
    pub details: Act,
    /// Catch a card held by "recount on request only" up with what it is behind on.
    pub refresh: Act,
    /// Install the axis' engine, or try again after it failed.
    pub engine: Act,
}

/// A wrapping prose line has no fixed height, so translations can grow vertically.
fn prose(text: String, color: u32, cx: &App) -> Div {
    div()
        .debug_selector(|| format!("an-ticks-prose-{text}"))
        .w_full()
        .min_w_0()
        .font_family(design::ui_font())
        .text_size(design::t_caption(cx))
        .text_color(moon(color))
        .child(
            div()
                .debug_selector(|| format!("an-ticks-prose-content-{text}"))
                .child(text),
        )
}

/// A short label beside a sibling in a wrapping row: it never shrinks, so a narrow row wraps
/// the label to the next line instead of folding its text into one glyph per line.
fn label(text: String, color: u32, cx: &App) -> Div {
    prose(text, color, cx)
        .w_auto()
        .min_w_auto()
        .flex_none()
        .whitespace_nowrap()
}

/// Give the layout probe a content-sized button using the active density tier.
fn button(
    id: &'static str,
    key: &'static str,
    variant: MoonButtonVariant,
    enabled: bool,
    act: Act,
) -> Div {
    button_labelled(id, t!(key).to_string(), variant, enabled, act)
}

/// [`button`] under a label already worded.
fn button_labelled(
    id: &'static str,
    label: String,
    variant: MoonButtonVariant,
    enabled: bool,
    act: Act,
) -> Div {
    tagged(
        id,
        MoonButton::new(id)
            .variant(variant)
            .mono(false)
            .label(label)
            .disabled(!enabled)
            .on_click(move |_, window, app| act(window, app))
            .render(),
    )
}

/// Keep a warning bullet outside its wrapping text, including in a narrow side dock.
fn warning(text: String, p: MoonPalette, cx: &App) -> Div {
    h_flex()
        .w_full()
        .items_start()
        .gap(design::ui_px(cx, 6.0))
        .child(
            div()
                .flex_none()
                .font_family(design::ui_font())
                .text_color(moon(p.amber))
                .child("•"),
        )
        .child(prose(text, p.text_soft, cx).flex_1())
}

/// What the base column prints where the model could not replay the strategies as they stand.
const NO_BASE: &str = "—";

/// The base column's figure: the replayed strategies' profit, or the absence mark.
fn base_text(base: Option<f64>) -> String {
    base.map_or_else(|| NO_BASE.to_string(), fmt_signed)
}

/// Widths of the profit block's fact, base, arrow and V1 columns, shared by its head and every
/// row. The arrow sits between the base and V1: that pair is the comparison the verdict makes.
#[derive(Clone, Copy)]
struct ProfitCols {
    /// `None` on "Backtest": nobody traded its tapes in life.
    fact: Option<Pixels>,
    base: Pixels,
    /// `None` on a narrow host: the arrow column drops and the other four stay aligned.
    arrow: Option<Pixels>,
    v1: Pixels,
}

impl ProfitCols {
    /// Size each figure column to the widest of its head and its figures, so heads sit over them.
    fn measure(axis: TicksAxis, rows: &[&ProfitRow], arrow: bool, cx: &App) -> Self {
        let width = |head: &str, text: fn(&ProfitRow) -> String| {
            let normal = FontWeight::NORMAL.0;
            if covers::active() {
                return design::font_w_px(cx, 78.0)
                    .max(px(design::ui_caption_text_width(cx, head, normal)));
            }
            let widest = rows
                .iter()
                .map(|row| design::mono_body_text_width(cx, &text(row), normal))
                .fold(design::ui_caption_text_width(cx, head, normal), f32::max);
            // The estimate sums advances without kerning; one pixel keeps a rounded glyph whole.
            px(widest.ceil() + 1.0)
        };
        Self {
            fact: (axis == TicksAxis::Model).then(|| {
                width(&t!("analytics.ticks.sum.col_fact"), |row| {
                    fmt_signed(row.fact)
                })
            }),
            base: width(&t!(axis.words("analytics.ticks.sum.col_base")), |row| {
                base_text(row.base)
            }),
            arrow: arrow.then(|| {
                px(design::mono_body_text_width(cx, "→", FontWeight::NORMAL.0).ceil() + 1.0)
            }),
            v1: width(&t!(axis.words("analytics.ticks.sum.col_v1")), |row| {
                fmt_signed(row.variant)
            }),
        }
    }

    /// Lay a label column and the figure cells out as one grid row, each cell's content
    /// right-aligned inside its fixed column.
    fn row(self, label: Div, cells: [Div; 4], cx: &App) -> Div {
        let [fact, base, arrow, v1] = cells;
        let cell =
            |content: Div, w: Pixels| div().flex_none().w(w).flex().justify_end().child(content);
        h_flex()
            .w_full()
            .items_start()
            .gap(design::ui_px(cx, 12.0))
            .child(label.flex_1().min_w_0())
            .children(self.fact.map(|w| cell(fact, w)))
            .child(cell(base, self.base))
            .children(self.arrow.map(|w| cell(arrow, w).justify_center()))
            .child(cell(v1, self.v1))
    }
}

/// Column heads share the figure columns, right-aligned over the numbers they name.
fn profit_head(axis: TicksAxis, head: String, cols: ProfitCols, p: MoonPalette, cx: &App) -> Div {
    let caption = |key: &str, sel: &'static str| {
        div()
            .debug_selector(move || sel.to_string())
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_muted))
            .whitespace_nowrap()
            .child(t!(axis.words(key)).to_string())
    };
    let heads = [
        caption("analytics.ticks.sum.col_fact", "an-ticks-sum-col-fact"),
        caption("analytics.ticks.sum.col_base", "an-ticks-sum-col-base"),
        div(),
        caption("analytics.ticks.sum.col_v1", "an-ticks-sum-col-v1"),
    ];
    let head = div().child(label(head, p.text_muted, cx));
    // A narrow host has no room for the block's own head beside three column heads: it takes
    // the line above them, and the column heads keep their places over the figures.
    if cols.arrow.is_none() {
        return v_flex()
            .w_full()
            .gap(design::ui_px(cx, 2.0))
            .child(head)
            .child(cols.row(div(), heads, cx));
    }
    cols.row(head, heads, cx)
}

/// Keep separate mono figures; the unseen variant uses danger when it underperforms what the
/// verdict holds it against on that slice — the base, or the fact where there is no base.
fn profit_row(
    row: &ProfitRow,
    id: &'static str,
    cols: ProfitCols,
    holdout: bool,
    p: MoonPalette,
    cx: &App,
) -> Div {
    let cell = |text: String, sel: String, color: u32| {
        div()
            .debug_selector(move || sel.clone())
            .font_family(design::mono())
            .text_size(design::t_body(cx))
            .whitespace_nowrap()
            .text_color(moon(color))
            .child(crate::analytics::covered_pnl(text))
    };
    let figure = |value: f64, sel: String, color: u32| cell(fmt_signed(value), sel, color);
    v_flex()
        .w_full()
        .gap(design::ui_px(cx, 4.0))
        .child(
            cols.row(
                v_flex()
                    .font_family(design::ui_font())
                    .text_size(design::t_body(cx))
                    .child(row.label.clone())
                    .child(
                        prose(row.sub.clone(), p.text_muted, cx)
                            .id(id)
                            .tooltip(crate::panels::common::text_tooltip(row.n.to_string())),
                    ),
                [
                    figure(row.fact, format!("{id}-fact"), sign_color(p, row.fact)),
                    cell(
                        base_text(row.base),
                        format!("{id}-base"),
                        row.base.map_or(p.text_muted, |base| sign_color(p, base)),
                    ),
                    div()
                        .font_family(design::mono())
                        .text_size(design::t_body(cx))
                        .text_color(moon(p.text_muted))
                        .child("→"),
                    figure(
                        row.variant,
                        format!("{id}-v1"),
                        if holdout {
                            crate::analytics::tuner::split::holdout_color(
                                row.variant,
                                Some(row.reference()),
                                p,
                            )
                        } else {
                            sign_color(p, row.variant)
                        },
                    ),
                ],
                cx,
            ),
        )
        .children(
            row.open_line
                .clone()
                .map(|line| crate::analytics::covered_pnl(warning(line, p, cx))),
        )
}

/// One check of the answer: its mark, what is checked, and what came of it.
fn check_row(row: &CheckRow, id: &'static str, p: MoonPalette, cx: &App) -> Stateful<Div> {
    let (mark, color) = match row.passed {
        Some(true) => ("✓", p.green),
        Some(false) => ("✗", p.amber),
        None => ("—", p.text_muted),
    };
    h_flex()
        .id(id)
        .debug_selector(move || id.to_string())
        .w_full()
        .flex_wrap()
        .items_start()
        .gap(design::ui_px(cx, 8.0))
        .tooltip(crate::panels::common::text_tooltip(row.tip.clone()))
        .child(
            div()
                .flex_none()
                .font_family(design::ui_font())
                .text_size(design::t_body(cx))
                .text_color(moon(color))
                .child(covers::covered_whole(mark)),
        )
        .child(label(row.label.clone(), p.text, cx))
        .child(covers::covered_whole(
            prose(row.value.clone(), p.text_soft, cx).flex_1(),
        ))
}

/// One inline question holds every warning computed at preparation, without another modal.
fn confirmation(
    model: &ConfirmModel,
    acts: &SummaryActs,
    enabled: bool,
    p: MoonPalette,
    cx: &App,
) -> Div {
    let mut body = v_flex()
        .w_full()
        .min_w_0()
        .gap(design::ui_px(cx, 8.0))
        .p(design::ui_px(cx, 10.0))
        .rounded(design::r_container(cx))
        .bg(moon_alpha(p.blue, 0.1))
        .border_1()
        .border_color(moon(p.blue))
        .child(prose(model.title.clone(), p.text, cx));
    if let Some(reason) = &model.reason {
        body = body.child(
            prose(reason.clone(), p.amber, cx)
                .when(model.bold_reason, |line| line.font_weight(FontWeight::BOLD)),
        );
    }
    for warn in &model.warns {
        body = body.child(warning(warn.clone(), p, cx));
    }
    body.child(
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(design::ui_px(cx, 6.0))
            .child(button(
                "an-ticks-sum-confirm-yes",
                "analytics.ticks.sum.confirm_yes",
                MoonButtonVariant::Blue,
                enabled,
                acts.confirm.clone(),
            ))
            .child(button(
                "an-ticks-sum-confirm-no",
                "analytics.ticks.sum.confirm_no",
                MoonButtonVariant::Ghost,
                true,
                acts.cancel.clone(),
            )),
    )
}

/// The verdict: its tag and its sentence, as one line with the whole sentence in the tooltip where
/// it is pinned above the fields.
fn verdict_el(m: &SummaryModel, p: MoonPalette, cx: &App) -> AnyElement {
    let private = matches!(
        m.verdict,
        Verdict::Apply | Verdict::DontApply(_) | Verdict::NoBetter
    );
    let (tag, color) = match &m.verdict {
        Verdict::Apply => (MoonTag::positive(), p.green),
        Verdict::DontApply(_) => (MoonTag::warning(), p.amber),
        Verdict::Cannot(_) | Verdict::NoEngine(EngineState::Failed(_)) => {
            (MoonTag::danger(), p.red)
        }
        Verdict::Idle
        | Verdict::Running { .. }
        | Verdict::Unchecked(_)
        | Verdict::NoBetter
        | Verdict::NoEngine(_) => (MoonTag::new(), p.text_muted),
    };
    let tag = tagged("an-ticks-sum-tag", tag.mono(false).child(m.tag.clone()));
    let row = h_flex()
        .w_full()
        .gap(design::ui_px(cx, 10.0))
        .p(design::ui_px(cx, 10.0))
        .rounded(design::r_container(cx))
        .bg(moon_alpha(color, 0.1));
    if m.pinned {
        return covers::covered_if(
            private,
            row.items_center().child(tag.flex_none()).child(
                div()
                    .id("an-ticks-sum-line")
                    .debug_selector(|| "an-ticks-sum-line".to_string())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(design::t_caption(cx))
                    .tooltip(crate::panels::common::text_tooltip(m.sentence.clone()))
                    .child(covers::covered_if(
                        matches!(m.verdict, Verdict::Cannot(_)),
                        m.sentence.clone(),
                    )),
            ),
        );
    }
    covers::covered_if(
        private,
        row.flex_wrap()
            .items_start()
            .child(tag)
            .child(covers::covered_if(
                matches!(m.verdict, Verdict::Cannot(_)),
                prose(m.sentence.clone(), p.text, cx).flex_1(),
            )),
    )
}

/// The verdict of a finished search where it is pinned above the fields. Its height is one for every
/// verdict: it stands over the field being typed into (issue #1342).
pub(in crate::analytics::tuner) fn pinned_verdict_el(
    m: &SummaryModel,
    p: MoonPalette,
    cx: &App,
) -> Option<AnyElement> {
    m.pinned.then(|| {
        div()
            .w_full()
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 10.0))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .text_color(moon(p.text))
            .child(verdict_el(m, p, cx))
            .into_any_element()
    })
}

/// Render a summary using only owned model data and callbacks.
///
/// Args:
///     m: The current displayed variant's advice and inline-confirmation snapshot.
///     acts: Actions supplied without a live view dependency.
///     arrow: Whether the host is wide enough for the profit block's arrow column; the same
///         width decision as the grid's range columns.
///     p: Active palette for advice and signed profit colours.
///     cx: Application context providing scale and localized captions.
///
/// Returns:
///     A naturally growing card; its caller owns the only vertical scroll container.
pub(in crate::analytics::tuner) fn summary_card_el(
    m: &SummaryModel,
    acts: &SummaryActs,
    arrow: bool,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let mut body = v_flex()
        .w_full()
        .flex_none()
        .min_w_0()
        .gap(design::ui_px(cx, 10.0))
        .px(design::ui_px(cx, 12.0))
        .py(design::ui_px(cx, 10.0))
        .children((!m.pinned).then(|| verdict_el(m, p, cx)));
    if m.behind {
        // "Recount on request only": the card stands as last read; Refresh catches it up. Off
        // while a search runs — the reload would stop it.
        let running = matches!(m.verdict, Verdict::Running { .. });
        body = body.child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .child(
                    prose(
                        t!("analytics.ticks.sum.behind").to_string(),
                        p.text_muted,
                        cx,
                    )
                    .flex_1(),
                )
                .child(button(
                    "an-ticks-sum-refresh",
                    "analytics.ticks.sum.refresh",
                    MoonButtonVariant::Soft,
                    !running,
                    acts.refresh.clone(),
                )),
        );
    }
    if let Verdict::Running {
        done,
        total,
        permille,
        left,
        points,
        stopping,
    } = &m.verdict
    {
        let pct = (f32::from(*permille) / 10.0).clamp(0.0, 100.0);
        body = body
            .child(
                MoonProgress::new("an-ticks-sum-progress")
                    .value(pct)
                    .color(p.blue),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap(design::ui_px(cx, 8.0))
                    .child(label(
                        progress_text(*done, *total, *points),
                        p.text_muted,
                        cx,
                    ))
                    .children(left.map(|time| {
                        label(
                            t!("analytics.ticks.sum.left", time = duration_text(time)).to_string(),
                            p.text_muted,
                            cx,
                        )
                    })),
            )
            // "Stopping…" goes BESIDE Stop, never above it (issue #1342): above, it appeared at the
            // moment of the click and pushed the button down from under the pointer. Stop opens
            // the row and is pinned to its top, so a sentence that wraps to more lines than the
            // button is tall grows the row downward and never re-centres the button.
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(design::ui_px(cx, 8.0))
                    .child(
                        button(
                            "an-ticks-sum-stop",
                            "analytics.ticks.sum.stop",
                            MoonButtonVariant::Soft,
                            !*stopping,
                            acts.stop.clone(),
                        )
                        .flex_none()
                        .self_start(),
                    )
                    // A sentence, not a short label: it wraps instead of pushing past a narrow
                    // card.
                    .children((*stopping).then(|| {
                        prose(
                            t!("analytics.ticks.sum.stopping").to_string(),
                            p.text_muted,
                            cx,
                        )
                        .flex_1()
                    })),
            );
    } else if let Verdict::NoEngine(state) = &m.verdict {
        // Pinned above the fields like a running search, so it stays as short as one: the state
        // and the button that moves it on.
        if let EngineState::Downloading(pct) = state {
            body = body.child(
                MoonProgress::new("an-ticks-sum-progress")
                    .value(f32::from(*pct).min(100.0))
                    .color(p.blue),
            );
        }
        body = body.children(state.action().map(|label| {
            button_labelled(
                "an-ticks-sum-engine",
                label,
                MoonButtonVariant::Blue,
                true,
                acts.engine.clone(),
            )
        }));
        if let Some(error) = &m.write_error {
            body = body.child(covers::covered_whole(prose(error.clone(), p.red, cx)));
        }
    } else {
        if m.train.is_some() || m.holdout.is_some() {
            let unit = crate::analytics::pnl_unit_label();
            let head = if unit.is_empty() {
                t!("analytics.ticks.sum.profit_head").to_string()
            } else {
                format!("{}, {unit}", t!("analytics.ticks.sum.profit_head"))
            };
            let rows: Vec<&ProfitRow> = m.train.iter().chain(&m.holdout).collect();
            let cols = ProfitCols::measure(m.axis, &rows, arrow, cx);
            body = body.child(profit_head(m.axis, head, cols, p, cx));
            if let Some(row) = &m.train {
                body = body.child(profit_row(
                    row,
                    "an-ticks-sum-train-count",
                    cols,
                    false,
                    p,
                    cx,
                ));
            }
            if let Some(row) = &m.holdout {
                body = body.child(profit_row(
                    row,
                    "an-ticks-sum-hold-count",
                    cols,
                    true,
                    p,
                    cx,
                ));
            }
            if let Some(fact) = &m.fact_holdout {
                body = body.child(crate::analytics::tuner::split::fact_line(fact, p, cx));
            }
            for (row, id) in m
                .checks
                .iter()
                .zip(["an-ticks-sum-best", "an-ticks-sum-beside"])
            {
                body = body.child(check_row(row, id, p, cx));
            }
        }
        if !m.changes.is_empty() {
            let mut changed = v_flex()
                .w_full()
                .gap(design::ui_px(cx, 5.0))
                .pt(design::ui_px(cx, 8.0))
                .border_t_1()
                .border_color(moon(p.border))
                .when(design::is_facet(cx), |el| {
                    design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
                })
                .child(
                    prose(m.changed_header.clone(), p.text_muted, cx)
                        .font_weight(FontWeight::SEMIBOLD),
                );
            for row in &m.changes {
                let parameter = |value: &str| {
                    if super::super::grid::private_parameter(&row.key, value) {
                        covers::inline_caption(value.to_owned())
                    } else {
                        value.to_owned().into_any_element()
                    }
                };
                changed = changed.child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_start()
                        .gap(design::ui_px(cx, 8.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .flex_wrap()
                                .gap(design::ui_px(cx, 4.0))
                                .font_family(design::ui_font())
                                .text_size(design::t_body(cx))
                                .child(div().child(row.key.clone()))
                                .child(
                                    div()
                                        .text_size(design::t_caption(cx))
                                        .text_color(moon(p.text_muted))
                                        .child(covers::covered_if(
                                            covers::active()
                                                && !crate::strategies::sections::known_heading(
                                                    &row.section,
                                                ),
                                            row.section.clone(),
                                        )),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .flex_wrap()
                                .gap(design::ui_px(cx, 8.0))
                                .font_family(design::mono())
                                .text_size(design::t_body(cx))
                                .child(
                                    div()
                                        .debug_selector(|| {
                                            format!("an-ticks-change-old-{}", row.key)
                                        })
                                        .text_color(moon(p.text_muted))
                                        .child(parameter(&row.old)),
                                )
                                .child(div().text_color(moon(p.text_muted)).child("→"))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(parameter(&row.new)),
                                ),
                        ),
                );
            }
            body = body.child(changed);
        }
        if let Some(note) = &m.stopped {
            body = body.child(warning(note.clone(), p, cx));
        }
        if (m.can_reset || m.train.is_some()) && !m.warnings.is_empty() {
            let mut warns = v_flex().w_full().gap(design::ui_px(cx, 6.0));
            for warn in &m.warnings {
                warns = warns.child(covers::covered_whole(warning(warn.clone(), p, cx)));
            }
            body = body.child(warns);
        }
        if m.can_reset {
            let actions = h_flex().w_full().flex_wrap().gap(design::ui_px(cx, 6.0));
            let actions = actions.child(button(
                "an-ticks-sum-reset",
                "analytics.ticks.sum.reset",
                MoonButtonVariant::Ghost,
                true,
                acts.reset.clone(),
            ));
            body = body.child(actions).child(prose(
                t!("analytics.ticks.sum.write_note").to_string(),
                p.text_muted,
                cx,
            ));
        }
        // The write consent is NOT drawn here: the card scrolls under the field grid, out of sight
        // of the Save that asks for it, so the consent opens in the pinned header instead
        // (`parameters_header`).
        if let Some(error) = &m.write_error {
            body = body.child(covers::covered_whole(prose(error.clone(), p.red, cx)));
        }
        if !m.details.is_empty() {
            let act = acts.details.clone();
            let caret = collapse_caret(
                "an-ticks-sum-details",
                !m.details_open,
                t!("analytics.ticks.sum.details").to_string(),
                t!("analytics.ticks.sum.details").to_string(),
                p,
                move |_, window, app| act(window, app),
            );
            let mut details = v_flex()
                .w_full()
                .gap(design::ui_px(cx, 6.0))
                .pt(design::ui_px(cx, 8.0))
                .border_t_1()
                .border_color(moon(p.border))
                .when(design::is_facet(cx), |el| {
                    design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
                })
                .child(
                    h_flex()
                        .w_full()
                        .gap(design::ui_px(cx, 6.0))
                        .child(tagged("an-ticks-sum-details", caret))
                        .child(prose(
                            t!("analytics.ticks.sum.details").to_string(),
                            p.text_muted,
                            cx,
                        )),
                );
            if m.details_open {
                for (label, value) in &m.details {
                    details = details.child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap(design::ui_px(cx, 8.0))
                            .child(prose(label.clone(), p.text_muted, cx).flex_1())
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(design::mono())
                                    .text_size(design::t_caption(cx))
                                    .text_color(moon(p.text))
                                    .child(value.clone()),
                            ),
                    );
                }
            }
            body = body.child(details);
        }
    }
    v_flex()
        .id("an-ticks-sum")
        .debug_selector(|| "an-ticks-sum".to_string())
        .w_full()
        .flex_none()
        .min_w_0()
        .font_family(design::ui_font())
        .text_size(design::t_body(cx))
        .text_color(moon(p.text))
        .child(body)
        .into_any_element()
}

/// Whether the header lights Save and Make a copy.
///
/// The card's loading face is left out on purpose: a reload of the same scope shows the scope's
/// last verdict and does not change what a write sends, and a reload follows every report move
/// on a live fleet (issue #1332). A scope change is already refused by `write_enabled`
/// (`TicksState::write_scope_settled`); a running search still holds the buttons.
pub(super) fn header_write_enabled(m: &SummaryModel) -> bool {
    m.write_enabled && m.can_reset && !matches!(m.verdict, Verdict::Running { .. })
}

/// Put Copy and Save in the shared header without changing their guarded consent callbacks, and
/// the write consent under them while it is open.
///
/// The consent belongs to Save, and since the result card moved under the field grid (issue
/// #1342) the card is usually out of sight when Save is pressed: drawn there, the question was
/// asked where nobody could see it and Save looked dead. Under Save, in the pinned header, it
/// opens beneath the button that asked it, and the fields stay untouched while it is answered.
pub(in crate::analytics::tuner) fn parameters_header(
    m: &SummaryModel,
    acts: &SummaryActs,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let consent = m.confirm.as_ref().map(|confirm| {
        div()
            .w_full()
            .min_w_0()
            .px(design::ui_px(cx, 12.0))
            .pb(design::ui_px(cx, 10.0))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .text_color(moon(p.text))
            .child(covers::guarded_layer(confirmation(
                confirm,
                acts,
                m.write_enabled,
                p,
                cx,
            )))
    });
    let handlers = crate::analytics::tuner::shell::ToolbarActs {
        on_copy: acts.copy.clone(),
        on_save: acts.write.clone(),
    };
    let write = crate::analytics::tuner::shell::ToolbarWrite {
        changed_coins: 0,
        enabled: header_write_enabled(m),
        copy: m.copy_visible,
        dirty: m.can_reset,
    };
    let toolbar = div()
        .id("tuner-ticks-parameters-header")
        .tooltip(crate::panels::common::text_tooltip(format!(
            "{} · {}",
            m.title, m.scope_label
        )))
        .child(crate::analytics::tuner::shell::toolbar_el(
            m.axis.kind(),
            t!("analytics.tuner.fields_title").to_string(),
            m.loading.then(|| t!("common.loading").to_string()),
            Some(&write),
            &handlers,
            cx,
        ));
    v_flex()
        .w_full()
        .min_w_0()
        .child(toolbar)
        .children(consent)
        .into_any_element()
}
